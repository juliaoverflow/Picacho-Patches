//! LibrePGP's Kyber (public-key algorithm 8): ML-KEM-768 or -1024 together
//! with ECDH, in version 5 subkeys (draft-koch-librepgp-05, sections 5.1,
//! 5.6.7 and 14).
//!
//! Not RFC 9980's ML-KEM: the framing, the key derivation and the choice of
//! curves differ.

use bytes::Bytes;
use cshake::{
    CShake256,
    digest::{ExtendableOutput, Update, XofReader},
};
use elliptic_curve::Generate;
use ml_kem::{
    DecapsulationKey, EncapsulationKey, MlKem768, MlKem1024,
    kem::{Decapsulate, Encapsulate, KeyExport},
};
use rand::CryptoRng;
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{
    crypto::{aes_kw, hash::HashAlgorithm, sym::SymmetricKeyAlgorithm},
    errors::{Result, bail, ensure, ensure_eq, format_err, unsupported_err},
    parsing_reader::BufReadParsing,
    ser::Serialize,
    types::{Fingerprint, PkeskBytes, librepgp, pad_key},
};

/// The curves GnuPG offers with Kyber, but Brainpool's P-512, which RustCrypto doesn't have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Curve {
    X25519,
    X448,
    BrainpoolP256r1,
    BrainpoolP384r1,
}

impl Curve {
    fn from_oid(oid: &[u8]) -> Option<Self> {
        match oid {
            [0x2b, 0x65, 0x6e] => Some(Self::X25519),
            [0x2b, 0x65, 0x6f] => Some(Self::X448),
            [0x2b, 0x24, 3, 3, 2, 8, 1, 1, 0x07] => Some(Self::BrainpoolP256r1),
            [0x2b, 0x24, 3, 3, 2, 8, 1, 1, 0x0b] => Some(Self::BrainpoolP384r1),
            _ => None,
        }
    }

    fn hash(self) -> HashAlgorithm {
        match self {
            Self::X25519 | Self::BrainpoolP256r1 => HashAlgorithm::Sha3_256,
            Self::X448 | Self::BrainpoolP384r1 => HashAlgorithm::Sha3_512,
        }
    }

    /// `point` as it goes into the key derivation: what a leading zero or prefix makes of it on
    /// the wire undone.
    fn point(self, point: &[u8]) -> Result<Vec<u8>> {
        Ok(match (self, point) {
            (Self::X25519, [0x40, point @ ..]) if point.len() == 32 => point.to_vec(),
            (Self::X25519, point) => pad_key::<32>(point)?.to_vec(),
            (Self::X448, point) => pad_key::<56>(point)?.to_vec(),
            (Self::BrainpoolP256r1 | Self::BrainpoolP384r1, point) => point.to_vec(),
        })
    }

    /// A new secret, as key packets hold it.
    fn scalar<R: CryptoRng + ?Sized>(self, rng: &mut R) -> Zeroizing<Vec<u8>> {
        let mut any = |len| {
            let mut scalar = Zeroizing::new(vec![0; len]);
            rng.fill_bytes(&mut scalar);
            scalar
        };
        match self {
            Self::X25519 => any(32),
            Self::X448 => any(56),
            Self::BrainpoolP256r1 => {
                let secret = bp256::r1::SecretKey::generate_from_rng(rng);
                Zeroizing::new(secret.to_bytes().to_vec())
            }
            Self::BrainpoolP384r1 => {
                let secret = bp384::r1::SecretKey::generate_from_rng(rng);
                Zeroizing::new(secret.to_bytes().to_vec())
            }
        }
    }

    /// The product of `secret`, as key packets hold it, and `point`, or of the curve's base point.
    fn multiply(self, secret: &[u8], point: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>> {
        Ok(match self {
            Self::X25519 => {
                let mut secret = Zeroizing::new(pad_key::<32>(secret)?);
                secret.reverse();
                let secret = x25519_dalek::StaticSecret::from(*secret);
                let Some(point) = point else {
                    let public = x25519_dalek::PublicKey::from(&secret);
                    return Ok(Zeroizing::new(public.as_bytes().to_vec()));
                };
                let point: [u8; 32] = point
                    .try_into()
                    .map_err(|_| format_err!("invalid X25519 point"))?;
                let shared = secret.diffie_hellman(&point.into());
                ensure!(shared.was_contributory(), "all-zero X25519 shared secret");
                Zeroizing::new(shared.as_bytes().to_vec())
            }
            Self::X448 => {
                let secret = Zeroizing::new(pad_key::<56>(secret)?);
                let secret = x448::StaticSecret::from(*secret);
                let Some(point) = point else {
                    let public = x448::PublicKey::from(&secret);
                    return Ok(Zeroizing::new(public.as_bytes().to_vec()));
                };
                let point = x448::PublicKey::from_bytes(point)
                    .ok_or_else(|| format_err!("invalid X448 point"))?;
                Zeroizing::new(secret.diffie_hellman(&point).as_bytes().to_vec())
            }
            Self::BrainpoolP256r1 => {
                multiply_sec1::<bp256::BrainpoolP256r1>(&pad_key::<32>(secret)?, point)?
            }
            Self::BrainpoolP384r1 => {
                multiply_sec1::<bp384::BrainpoolP384r1>(&pad_key::<48>(secret)?, point)?
            }
        })
    }
}

/// The product as a whole point, uncompressed. That is what GnuPG derives the key from, not the x
/// coordinate the draft names in section 14.1.2.
fn multiply_sec1<C>(secret: &[u8], point: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>>
where
    C: elliptic_curve::CurveArithmetic + elliptic_curve::point::PointCompression,
    elliptic_curve::FieldBytesSize<C>: elliptic_curve::sec1::ModulusSize,
    elliptic_curve::AffinePoint<C>:
        elliptic_curve::sec1::FromSec1Point<C> + elliptic_curve::sec1::ToSec1Point<C>,
{
    use elliptic_curve::{PublicKey, SecretKey, group::Curve as _};

    let secret = SecretKey::<C>::from_slice(secret)?;
    let product = match point {
        Some(point) => {
            ensure_eq!(point.first(), Some(&4), "compressed point");
            let point = PublicKey::<C>::from_sec1_bytes(point)?.to_projective();
            PublicKey::from_affine((point * *secret.to_nonzero_scalar()).to_affine())?
        }
        None => secret.public_key(),
    };
    Ok(Zeroizing::new(product.to_sec1_bytes().into_vec()))
}

/// Kyber public key material.
#[derive(derive_more::Debug, Clone, PartialEq, Eq)]
pub struct KyberPublicParams {
    /// As the packet has it, which the fingerprint and so the key derivation cover.
    #[debug("{}", hex::encode(data))]
    data: Bytes,
    /// The curve and its point, where the curve is supported, and ML-KEM's key.
    curve: Option<Curve>,
    #[debug(skip)]
    point: Vec<u8>,
    #[debug(skip)]
    ml_kem: Bytes,
}

impl KyberPublicParams {
    pub(crate) fn try_from_slice(data: &[u8]) -> Result<Self> {
        let mut i = data;
        let oid_len = i.read_u8()?;
        let curve = Curve::from_oid(&i.take_bytes(oid_len.into())?);
        let point = librepgp::read_sos(&mut i)?;
        let point = match curve {
            Some(curve) => curve.point(point.as_ref())?,
            None => Vec::new(),
        };
        let ml_kem = read_counted(&mut i)?;
        ensure!(i.is_empty(), "trailing data after a Kyber public key");
        check_ml_kem_public(&ml_kem)?;
        Ok(Self {
            data: Bytes::copy_from_slice(data),
            curve,
            point,
            ml_kem,
        })
    }

    /// Whether messages to the key can be decrypted, and made: not where its curve isn't one of
    /// those supported.
    pub fn is_supported(&self) -> bool {
        self.curve.is_some()
    }

    /// Encrypts a session key for `sym_alg` to the key with this `fingerprint` (section 14.1.5).
    pub fn encrypt<R: CryptoRng + ?Sized>(
        &self,
        rng: &mut R,
        sym_alg: SymmetricKeyAlgorithm,
        session_key: &[u8],
        fingerprint: &Fingerprint,
    ) -> Result<PkeskBytes> {
        ensure_eq!(session_key.len(), sym_alg.key_size(), "session key size");
        let curve = self.curve()?;
        let ephemeral = curve.scalar(rng);
        let ecdh_ciphertext = curve.multiply(&ephemeral, None)?;
        let shared = curve.multiply(&ephemeral, Some(&self.point))?;
        let (ml_kem_ciphertext, ml_kem_share) = ml_kem_encapsulate(rng, &self.ml_kem)?;
        let kek = key_encryption_key(
            &ecdh_share(curve, &shared, &ecdh_ciphertext, &self.point)?,
            &ecdh_ciphertext,
            &ml_kem_share,
            &ml_kem_ciphertext,
            sym_alg,
            fingerprint,
        )?;
        Ok(PkeskBytes::Kyber {
            ecdh_ciphertext: Bytes::copy_from_slice(&ecdh_ciphertext),
            ml_kem_ciphertext: ml_kem_ciphertext.into(),
            sym_alg,
            session_key: aes_kw::wrap(&*kek, session_key)?.into(),
        })
    }

    /// GnuPG's name for the curve, and the point as it keeps it.
    pub(crate) fn gnupg_curve(&self) -> Option<(&'static str, Vec<u8>)> {
        Some(match self.curve? {
            Curve::X25519 => ("Curve25519", [&[0x40], &self.point[..]].concat()),
            Curve::X448 => ("X448", self.point.clone()),
            Curve::BrainpoolP256r1 => ("brainpoolP256r1", self.point.clone()),
            Curve::BrainpoolP384r1 => ("brainpoolP384r1", self.point.clone()),
        })
    }

    /// ML-KEM's part.
    pub(crate) fn ml_kem(&self) -> &[u8] {
        &self.ml_kem
    }

    fn curve(&self) -> Result<Curve> {
        match self.curve {
            Some(curve) => Ok(curve),
            None => unsupported_err!("curve of a Kyber key"),
        }
    }
}

impl Serialize for KyberPublicParams {
    fn to_writer<W: std::io::Write>(&self, writer: &mut W) -> Result<()> {
        writer.write_all(&self.data)?;
        Ok(())
    }

    fn write_len(&self) -> usize {
        self.data.len()
    }
}

/// `$body` with `$set` as ML-KEM-768 or ML-KEM-1024.
macro_rules! ml_kem {
    ($is_768:expr, $set:ident => $body:expr) => {
        if $is_768 {
            type $set = MlKem768;
            $body
        } else {
            type $set = MlKem1024;
            $body
        }
    };
}

fn invalid_ml_kem<E>(_: E) -> crate::errors::Error {
    format_err!("invalid ML-KEM key or ciphertext")
}

fn check_ml_kem_public(key: &[u8]) -> Result<()> {
    ml_kem!(key.len() == 1184, Set => {
        let key = key.try_into().map_err(invalid_ml_kem)?;
        EncapsulationKey::<Set>::new(key).map_err(invalid_ml_kem)?;
    });
    Ok(())
}

/// The public key of an expanded secret key, which contains it (checked by its hash).
#[allow(deprecated)] // packets have the expanded form
fn ml_kem_public(secret: &[u8]) -> Result<Vec<u8>> {
    Ok(ml_kem!(secret.len() == 2400, Set => {
        let secret = secret.try_into().map_err(invalid_ml_kem)?;
        let key = DecapsulationKey::<Set>::from_expanded(secret).map_err(invalid_ml_kem)?;
        key.encapsulation_key().to_bytes().to_vec()
    }))
}

/// The ciphertext and the share.
fn ml_kem_encapsulate<R: CryptoRng + ?Sized>(
    rng: &mut R,
    public: &[u8],
) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>)> {
    Ok(ml_kem!(public.len() == 1184, Set => {
        let public = public.try_into().map_err(invalid_ml_kem)?;
        let key = EncapsulationKey::<Set>::new(public).map_err(invalid_ml_kem)?;
        let (ciphertext, share) = key.encapsulate_with_rng(rng);
        (ciphertext.to_vec(), Zeroizing::new(share.to_vec()))
    }))
}

#[allow(deprecated)] // packets have the expanded form
fn ml_kem_decapsulate(secret: &[u8], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    Ok(ml_kem!(secret.len() == 2400, Set => {
        let secret = secret.try_into().map_err(invalid_ml_kem)?;
        let key = DecapsulationKey::<Set>::from_expanded(secret).map_err(invalid_ml_kem)?;
        let ciphertext = ciphertext.try_into().map_err(invalid_ml_kem)?;
        Zeroizing::new(key.decapsulate(ciphertext).to_vec())
    }))
}

/// Octets after a four-octet count of them.
fn read_counted(i: &mut &[u8]) -> Result<Bytes> {
    let len = i.read_be_u32()?;
    Ok(i.take_bytes(len.try_into()?)?.freeze())
}

/// Kyber secret key material, as an unlocked packet has it.
#[derive(Clone, PartialEq, Eq, derive_more::Debug, ZeroizeOnDrop)]
pub struct SecretKey {
    #[debug("..")]
    data: Zeroizing<Vec<u8>>,
    #[zeroize(skip)]
    public: KyberPublicParams,
}

impl Serialize for SecretKey {
    fn to_writer<W: std::io::Write>(&self, writer: &mut W) -> Result<()> {
        writer.write_all(&self.data)?;
        Ok(())
    }

    fn write_len(&self) -> usize {
        self.data.len()
    }
}

/// A Kyber-encrypted session key, from a version 3 PKESK.
pub struct EncryptionFields<'a> {
    pub ecdh_ciphertext: &'a [u8],
    pub ml_kem_ciphertext: &'a [u8],
    pub sym_alg: SymmetricKeyAlgorithm,
    pub encrypted_session_key: &'a [u8],
    pub fingerprint: &'a Fingerprint,
}

impl SecretKey {
    /// Reads the secret key of `public`, which it has to be.
    pub(crate) fn try_from_slice(data: &[u8], public: &KyberPublicParams) -> Result<Self> {
        let key = Self {
            data: Zeroizing::new(data.to_vec()),
            public: public.clone(),
        };
        let (scalar, ml_kem) = key.parts()?;
        if let Some(curve) = public.curve {
            ensure!(
                *curve.multiply(scalar, None)? == public.point,
                "a Kyber key's ECDH parts don't belong together"
            );
        }
        ensure!(
            ml_kem_public(ml_kem)? == public.ml_kem,
            "a Kyber key's ML-KEM parts don't belong together"
        );
        Ok(key)
    }

    /// Puts a secret key together of its parts.
    pub(crate) fn from_parts(
        scalar: &[u8],
        ml_kem: &[u8],
        public: &KyberPublicParams,
    ) -> Result<Self> {
        let mut data = Zeroizing::new(Vec::with_capacity(scalar.len() + ml_kem.len() + 6));
        librepgp::secret_sos(scalar).to_writer(&mut *data)?;
        data.extend(u32::try_from(ml_kem.len())?.to_be_bytes());
        data.extend_from_slice(ml_kem);
        Self::try_from_slice(&data, public)
    }

    /// ECDH's scalar and ML-KEM's expanded key.
    pub(crate) fn parts(&self) -> Result<(&[u8], &[u8])> {
        let short = || format_err!("Kyber secret key is too short");
        let (bits, rest) = self.data.split_first_chunk::<2>().ok_or_else(short)?;
        let len = usize::from(u16::from_be_bytes(*bits)).div_ceil(8);
        let (scalar, rest) = rest.split_at_checked(len).ok_or_else(short)?;
        let (count, ml_kem) = rest.split_first_chunk::<4>().ok_or_else(short)?;
        ensure!(
            matches!(ml_kem.len(), 2400 | 3168)
                && u32::from_be_bytes(*count) as usize == ml_kem.len(),
            "ML-KEM secret key of {} octets",
            ml_kem.len()
        );
        Ok((scalar, ml_kem))
    }

    pub(crate) fn public(&self) -> &KyberPublicParams {
        &self.public
    }

    pub fn decrypt(&self, data: EncryptionFields<'_>) -> Result<Zeroizing<Vec<u8>>> {
        let curve = self.public.curve()?;
        let (scalar, ml_kem) = self.parts()?;
        let ecdh_ciphertext = curve.point(data.ecdh_ciphertext)?;
        let shared = curve.multiply(scalar, Some(&ecdh_ciphertext))?;
        let ml_kem_share = ml_kem_decapsulate(ml_kem, data.ml_kem_ciphertext)?;
        let kek = key_encryption_key(
            &ecdh_share(curve, &shared, &ecdh_ciphertext, &self.public.point)?,
            &ecdh_ciphertext,
            &ml_kem_share,
            data.ml_kem_ciphertext,
            data.sym_alg,
            data.fingerprint,
        )?;
        let key = aes_kw::unwrap(&*kek, data.encrypted_session_key)?;
        ensure_eq!(key.len(), data.sym_alg.key_size(), "session key size");
        Ok(key)
    }
}

/// Reads the algorithm-specific part of a version 3 PKESK, all of `data`.
pub(crate) fn read_esk(mut data: &[u8]) -> Result<PkeskBytes> {
    let ecdh_ciphertext = Bytes::copy_from_slice(librepgp::read_sos(&mut data)?.as_ref());
    let ml_kem_ciphertext = read_counted(&mut data)?;
    let sym_alg = data.read_u8().map(SymmetricKeyAlgorithm::from)?;
    let len = data.read_u8()?;
    let session_key = data.take_bytes(len.into())?.freeze();
    ensure!(data.is_empty(), "trailing data after a session key");
    Ok(PkeskBytes::Kyber {
        ecdh_ciphertext,
        ml_kem_ciphertext,
        sym_alg,
        session_key,
    })
}

/// Section 14.1.1 and 14.1.2.
fn ecdh_share(
    curve: Curve,
    shared: &[u8],
    ciphertext: &[u8],
    public: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let data = Zeroizing::new([shared, ciphertext, public].concat());
    Ok(Zeroizing::new(curve.hash().digest(&data)?))
}

/// The KEM key combiner (section 14.1.4).
fn key_encryption_key(
    ecdh_share: &[u8],
    ecdh_ciphertext: &[u8],
    ml_kem_share: &[u8],
    ml_kem_ciphertext: &[u8],
    sym_alg: SymmetricKeyAlgorithm,
    fingerprint: &Fingerprint,
) -> Result<Zeroizing<[u8; 32]>> {
    let Fingerprint::V5(fingerprint) = fingerprint else {
        bail!("Kyber is for version 5 keys");
    };
    ensure!(
        matches!(
            sym_alg,
            SymmetricKeyAlgorithm::AES128
                | SymmetricKeyAlgorithm::AES192
                | SymmetricKeyAlgorithm::AES256
        ),
        "Kyber is for AES session keys, not {:?}",
        sym_alg
    );
    let mut kek = Zeroizing::new([0; 32]);
    kmac256(
        b"OpenPGPCompositeKeyDerivationFunction",
        &[
            &1u32.to_be_bytes(),
            ecdh_share,
            ecdh_ciphertext,
            ml_kem_share,
            ml_kem_ciphertext,
            &[u8::from(sym_alg)],
            fingerprint,
        ],
        b"KDF",
        &mut *kek,
    );
    Ok(kek)
}

/// KMAC256 (NIST SP 800-185, section 4.3): cSHAKE256 over the padded key, the data and the output's
/// length.
fn kmac256(key: &[u8], data: &[&[u8]], customization: &[u8], out: &mut [u8]) {
    const RATE: usize = 136;
    /// `bits` in as few octets as hold it, and how many those are.
    fn encode(bits: usize) -> (Vec<u8>, u8) {
        let octets = bits.to_be_bytes();
        let zeros = octets.iter().take_while(|o| **o == 0).count();
        let octets: Vec<u8> = octets.into_iter().skip(zeros).collect();
        let len = octets.len() as u8;
        (octets, len)
    }
    let mut hash = CShake256::new_with_function_name(b"KMAC", customization);
    let (bits, len) = encode(key.len() * 8);
    let mut padded = Zeroizing::new(vec![1, RATE as u8, len]);
    padded.extend(bits);
    padded.extend_from_slice(key);
    let blocks = padded.len().div_ceil(RATE);
    padded.resize(blocks * RATE, 0);
    hash.update(&padded);
    for part in data {
        hash.update(part);
    }
    let (bits, len) = encode(out.len() * 8);
    hash.update(&bits);
    hash.update(&[len]);
    hash.finalize_xof().read(out);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NIST's KMAC samples 4, 5 and 6.
    #[test]
    fn kmac256_samples() {
        let key: Vec<u8> = (0x40..0x60).collect();
        let long: Vec<u8> = (0..200).collect();
        let samples: [(&[u8], &[u8], &str); 3] = [
            (
                &[0, 1, 2, 3],
                b"My Tagged Application",
                "20c570c31346f703c9ac36c61c03cb64c3970d0cfc787e9b79599d273a68d2f7f69d4cc3de9d104a351689f27cf6f5951f0103f33f4f24871024d9c27773a8dd",
            ),
            (
                &long,
                b"",
                "75358cf39e41494e949707927cee0af20a3ff553904c86b08f21cc414bcfd691589d27cf5e15369cbbff8b9a4c2eb17800855d0235ff635da82533ec6b759b69",
            ),
            (
                &long,
                b"My Tagged Application",
                "b58618f71f92e1d56c1b8c55ddd7cd188b97b4ca4d99831eb2699a837da2e4d970fbacfde50033aea585f1a2708510c32d07880801bd182898fe476876fc8965",
            ),
        ];
        for (data, customization, expected) in samples {
            let mut out = [0; 64];
            let (start, end) = data.split_at(data.len() / 3);
            kmac256(&key, &[start, end], customization, &mut out);
            assert_eq!(hex::encode(out), expected);
        }
    }
}
