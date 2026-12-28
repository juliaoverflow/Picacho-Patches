//! What LibrePGP's version 5 key packets have that RFC 9580's don't
//! (draft-koch-librepgp-05, sections 5.5.2, 5.5.3 and 5.6): the short OIDs of
//! X25519, X448 and Ed448, octet strings that keep their leading zeros, and
//! the counts around the secret key.

use std::io;

use byteorder::{BigEndian, WriteBytesExt};
use bytes::Bytes;
use const_oid::ObjectIdentifier;
use zeroize::Zeroizing;

use crate::{
    composed::RawSessionKey,
    crypto::{
        aead::AeadAlgorithm, checksum, ecc_curve::ECCCurve, ecdh, eddsa_legacy,
        hash::HashAlgorithm, public_key::PublicKeyAlgorithm, sym::SymmetricKeyAlgorithm,
    },
    errors::{Result, bail, ensure, ensure_eq, format_err, unsupported_err},
    parsing_reader::BufReadParsing,
    ser::Serialize,
    types::{
        EcdhKdfType, EcdhPublicParams, EcdhPublicParamsCurve, EddsaLegacyPublicParams,
        EncryptedSecretParams, Fingerprint, KeyDetails, KeyVersion, Mpi, PlainSecretParams,
        PublicParams, S2kParams, S2kUsage, SecretMpi, SecretParams, StringToKey, Tag, pad_key,
    },
};

/// Curve25519 for ECDH, under the OID only version 5 keys use.
pub(crate) const CURVE25519: ECCCurve =
    ECCCurve::Unknown(ObjectIdentifier::new_unwrap("1.3.101.110"));
/// Curve448 for ECDH.
pub(crate) const X448: ECCCurve = ECCCurve::Unknown(ObjectIdentifier::new_unwrap("1.3.101.111"));
/// Curve448 for EdDSA.
pub(crate) const ED448: ECCCurve = ECCCurve::Unknown(ObjectIdentifier::new_unwrap("1.3.101.113"));

/// `octets` as a "Strange Octet String": an MPI that keeps its leading zeros.
pub(crate) fn sos(octets: &[u8]) -> Mpi {
    Mpi::from_raw(Bytes::copy_from_slice(octets))
}

/// What ECDH's key derivation takes of the recipient's fingerprint: of a version 5 key's the first
/// 20 octets, as many as a version 4 key's has (section 13.5).
pub(crate) fn ecdh_fingerprint(fingerprint: &Fingerprint) -> &[u8] {
    match fingerprint {
        Fingerprint::V5(octets) => octets.first_chunk::<20>().expect("32 octets"),
        fingerprint => fingerprint.as_bytes(),
    }
}

/// Messages mustn't be encrypted to a version 5 key whose ECDH parameters aren't its curve's
/// (section 13.5.1). For the 384-bit curves the draft has AES-192, but GnuPG makes and takes keys
/// with AES-256.
pub(crate) fn check_ecdh_kdf(params: &EcdhPublicParams) -> Result<()> {
    use SymmetricKeyAlgorithm::{AES128, AES256};
    let expected = match &params.curve_params {
        EcdhPublicParamsCurve::Curve25519 { .. } => (HashAlgorithm::Sha256, AES128),
        EcdhPublicParamsCurve::X448 { .. } => (HashAlgorithm::Sha512, AES256),
        EcdhPublicParamsCurve::P384 { .. } | EcdhPublicParamsCurve::Brainpool384 { .. }
            if params.alg_sym == AES256 =>
        {
            (HashAlgorithm::Sha384, AES256)
        }
        params => (params.curve().hash_algo()?, params.curve().sym_algo()?),
    };
    ensure!(
        (params.hash, params.alg_sym) == expected,
        "unsupported KDF or KEK of a version 5 key"
    );
    Ok(())
}

/// `sos` of a secret, wiped when dropped.
pub(crate) fn secret_sos(octets: &[u8]) -> SecretMpi {
    SecretMpi::from_raw(octets)
}

/// Reads an octet string, with its leading zeros.
pub(crate) fn read_sos<B: io::BufRead>(mut i: B) -> Result<Mpi> {
    let bits = i.read_be_u16()?;
    ensure!(bits <= 16384, "octet string of {bits} bits is too long");
    Ok(Mpi::from_raw(
        i.take_bytes(usize::from(bits).div_ceil(8))?.freeze(),
    ))
}

/// Reads the public key material of a version 5 key, all of `data`.
///
/// Only what the draft lists: version 5 keys have none of RFC 9580's or
/// RFC 9980's algorithms.
pub(crate) fn read_v5_public(alg: PublicKeyAlgorithm, data: &[u8]) -> Result<PublicParams> {
    let params = match (alg, data) {
        (PublicKeyAlgorithm::ECDH, [3, 0x2b, 0x65, curve @ (0x6e | 0x6f), rest @ ..]) => {
            read_ecdh(*curve == 0x6e, rest)?
        }
        (PublicKeyAlgorithm::EdDSALegacy, [3, 0x2b, 0x65, 0x71, rest @ ..]) => {
            let point = pad_key::<57>(Mpi::try_from_reader(rest)?.as_ref())?;
            let key = ed448_goldilocks::VerifyingKey::from_bytes(&point)
                .map_err(|_| format_err!("invalid Ed448 public key"))?;
            PublicParams::EdDSALegacy(EddsaLegacyPublicParams::Ed448 { key })
        }
        #[cfg(feature = "pqc")]
        (PublicKeyAlgorithm::Kyber, _) => {
            PublicParams::Kyber(super::KyberPublicParams::try_from_slice(data)?)
        }
        (
            PublicKeyAlgorithm::RSA
            | PublicKeyAlgorithm::RSAEncrypt
            | PublicKeyAlgorithm::RSASign
            | PublicKeyAlgorithm::ElgamalEncrypt
            | PublicKeyAlgorithm::DSA
            | PublicKeyAlgorithm::ECDH
            | PublicKeyAlgorithm::ECDSA
            | PublicKeyAlgorithm::EdDSALegacy,
            _,
        ) => PublicParams::try_from_reader(alg, None, data)?,
        _ => unsupported_err!("algorithm {:?} in a version 5 key", alg),
    };
    // Its fingerprint is computed from the parsed form.
    let mut again = Vec::with_capacity(data.len());
    params.to_writer(&mut again)?;
    ensure!(again == data, "version 5 key material isn't canonical");

    Ok(params)
}

fn read_ecdh(is_25519: bool, mut i: &[u8]) -> Result<PublicParams> {
    let point = Mpi::try_from_reader(&mut i)?;
    let curve_params = if is_25519 {
        let Some((&0x40, point)) = point.as_ref().split_first() else {
            bail!("invalid X25519 public key");
        };
        let point: [u8; 32] = point
            .try_into()
            .map_err(|_| format_err!("invalid X25519 public key"))?;
        EcdhPublicParamsCurve::Curve25519 { p: point.into() }
    } else {
        let point = pad_key::<56>(point.as_ref())?;
        let p = x448::PublicKey::from_bytes(&point)
            .ok_or_else(|| format_err!("invalid X448 public key"))?;
        EcdhPublicParamsCurve::X448 { p }
    };
    i.read_tag(&[3, 1])?;
    let hash = i.read_u8().map(HashAlgorithm::from)?;
    let alg_sym = i.read_u8().map(SymmetricKeyAlgorithm::from)?;

    Ok(PublicParams::ECDH(EcdhPublicParams {
        curve_params,
        hash,
        alg_sym,
        ecdh_kdf_type: EcdhKdfType::Native,
    }))
}

/// Reads what follows the public key in a version 5 secret key packet.
pub(super) fn read_v5_secret(
    alg: PublicKeyAlgorithm,
    public_params: &PublicParams,
    mut i: &[u8],
) -> Result<SecretParams> {
    let usage = i.read_u8().map(S2kUsage::from)?;
    let count = i.read_u8()?;
    let fields = i.take_bytes(count.into())?.freeze();
    let s2k_params = read_s2k_params(usage, &fields)?;

    let len = i.read_be_u32()?;
    let secret = Zeroizing::new(i.take_bytes(len.try_into()?)?.to_vec());

    let params = if s2k_params == S2kParams::Unprotected {
        // The checksum isn't in the count.
        let found = u16::from_be_bytes(i.read_arr::<2>()?);
        ensure_eq!(
            found,
            checksum::calculate_simple(&secret),
            "Invalid checksum"
        );
        SecretParams::Plain(read_v5_plain(alg, public_params, &secret)?)
    } else {
        #[cfg(feature = "pqc")]
        if super::gnupg_sexp::is_sexp(&s2k_params)
            && let Some(plain) = super::gnupg_sexp::read_unlocked(public_params, &secret)?
        {
            ensure!(i.is_empty(), "failed to process full secret key material");
            return Ok(SecretParams::Plain(plain));
        }
        SecretParams::Encrypted(EncryptedSecretParams::new(
            Bytes::copy_from_slice(&secret),
            s2k_params,
        ))
    };
    ensure!(i.is_empty(), "failed to process full secret key material");
    Ok(params)
}

fn read_s2k_params(usage: S2kUsage, mut i: &[u8]) -> Result<S2kParams> {
    Ok(match usage {
        S2kUsage::Unprotected => {
            ensure!(i.is_empty(), "unexpected S2K fields");
            S2kParams::Unprotected
        }
        S2kUsage::Cfb => {
            let sym_alg = i.read_u8().map(SymmetricKeyAlgorithm::from)?;
            let s2k = StringToKey::try_from_reader(&mut i)?;
            let iv = Bytes::copy_from_slice(i);
            // GnuPG's stub for a key that is elsewhere has no IV.
            ensure!(
                iv.len() == sym_alg.block_size() || matches!(s2k, StringToKey::Private { .. }),
                "invalid IV length {}",
                iv.len()
            );
            S2kParams::Cfb { sym_alg, s2k, iv }
        }
        S2kUsage::Aead => {
            let sym_alg = i.read_u8().map(SymmetricKeyAlgorithm::from)?;
            let aead_mode = i.read_u8().map(AeadAlgorithm::from)?;
            ensure_eq!(aead_mode, AeadAlgorithm::Ocb, "only OCB is allowed");
            let s2k = StringToKey::try_from_reader(&mut i)?;
            // As long as a block, of which OCB's nonce is all but the last octet.
            let nonce = Bytes::copy_from_slice(i);
            ensure!(
                nonce.len() == 16 && nonce.last() == Some(&0),
                "invalid OCB nonce"
            );
            S2kParams::Aead {
                sym_alg,
                aead_mode,
                s2k,
                nonce,
            }
        }
        #[cfg(feature = "pqc")]
        S2kUsage::MalleableCfb => {
            let params = S2kParams::MalleableCfb {
                sym_alg: i.read_u8().map(SymmetricKeyAlgorithm::from)?,
                s2k: StringToKey::try_from_reader(&mut i)?,
                iv: Bytes::copy_from_slice(i),
            };
            // The draft rules it out, GnuPG uses it for this.
            ensure!(
                super::gnupg_sexp::is_sexp(&params),
                "S2K usage 255 in a version 5 key"
            );
            params
        }
        #[cfg(not(feature = "pqc"))]
        S2kUsage::MalleableCfb => unsupported_err!("S2K usage 255 in a version 5 key"),
        S2kUsage::LegacyCfb(_) => {
            unsupported_err!("S2K usage {:?} in a version 5 key", usage)
        }
    })
}

/// Reads unlocked secret key material, all of `data`.
fn read_v5_plain(
    alg: PublicKeyAlgorithm,
    public_params: &PublicParams,
    mut data: &[u8],
) -> Result<PlainSecretParams> {
    let params = match public_params {
        PublicParams::ECDH(EcdhPublicParams {
            curve_params: EcdhPublicParamsCurve::Curve25519 { .. },
            ..
        }) => {
            let secret = SecretMpi::try_from_reader(&mut data)?;
            PlainSecretParams::ECDH(ecdh::SecretKey::Curve25519Legacy(
                ecdh::Curve25519Legacy::try_from_bytes_rev(secret.as_ref())?,
            ))
        }
        PublicParams::ECDH(EcdhPublicParams {
            curve_params: EcdhPublicParamsCurve::X448 { .. },
            ..
        }) => {
            let secret = SecretMpi::try_from_reader(&mut data)?;
            let secret = Zeroizing::new(pad_key::<56>(secret.as_ref())?);
            PlainSecretParams::ECDH(ecdh::SecretKey::X448(secret))
        }
        PublicParams::EdDSALegacy(EddsaLegacyPublicParams::Ed448 { .. }) => {
            let secret = SecretMpi::try_from_reader(&mut data)?;
            let secret = Zeroizing::new(pad_key::<57>(secret.as_ref())?);
            PlainSecretParams::EdDSALegacy(eddsa_legacy::SecretKey::Ed448(
                crate::crypto::ed448::SecretKey::try_from_bytes(*secret)?,
            ))
        }
        #[cfg(feature = "pqc")]
        PublicParams::Kyber(public) => {
            return Ok(PlainSecretParams::Kyber(
                crate::crypto::librepgp_kyber::SecretKey::try_from_slice(data, public)?,
            ));
        }
        _ => {
            return PlainSecretParams::try_from_reader_no_checksum(
                data,
                KeyVersion::V5,
                alg,
                public_params,
            );
        }
    };
    ensure!(
        data.is_empty(),
        "failed to process full secret key material"
    );
    Ok(params)
}

/// The unlocked secret key material as a version 5 packet has it.
fn v5_plain(params: &PlainSecretParams) -> Result<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::new());
    match params {
        PlainSecretParams::EdDSALegacy(eddsa_legacy::SecretKey::Ed25519(key)) => {
            secret_sos(key.as_bytes()).to_writer(&mut *out)?;
        }
        PlainSecretParams::ECDH(ecdh::SecretKey::Curve25519Legacy(key)) => {
            secret_sos(&Zeroizing::new(key.to_bytes_rev())[..]).to_writer(&mut *out)?;
        }
        params => params.to_writer(&mut *out, KeyVersion::V5)?,
    }
    Ok(out)
}

/// Writes what follows the public key in a version 5 secret key packet.
pub(super) fn write_v5_secret<W: io::Write>(params: &SecretParams, writer: &mut W) -> Result<()> {
    match params {
        SecretParams::Plain(plain) => {
            #[cfg(feature = "pqc")]
            if let PlainSecretParams::Kyber(key) = plain
                && let Some(secret) = super::gnupg_sexp::write(key)?
            {
                writer.write_all(&super::gnupg_sexp::HEADER)?;
                writer.write_u32::<BigEndian>(secret.len().try_into()?)?;
                writer.write_all(&secret)?;
                return Ok(());
            }
            let secret = v5_plain(plain)?;
            writer.write_all(&[0, 0])?;
            writer.write_u32::<BigEndian>(secret.len().try_into()?)?;
            writer.write_all(&secret)?;
            writer.write_u16::<BigEndian>(checksum::calculate_simple(&secret))?;
        }
        SecretParams::Encrypted(locked) => {
            let mut fields = Vec::new();
            match locked.string_to_key_params() {
                S2kParams::Cfb { sym_alg, s2k, iv }
                | S2kParams::MalleableCfb { sym_alg, s2k, iv } => {
                    fields.push(u8::from(*sym_alg));
                    s2k.to_writer(&mut fields)?;
                    fields.extend_from_slice(iv);
                }
                S2kParams::Aead {
                    sym_alg,
                    aead_mode,
                    s2k,
                    nonce,
                } => {
                    fields.extend([u8::from(*sym_alg), u8::from(*aead_mode)]);
                    s2k.to_writer(&mut fields)?;
                    fields.extend_from_slice(nonce);
                }
                params => unsupported_err!("{:?} in a version 5 key", params),
            }
            writer.write_u8(locked.string_to_key_id())?;
            writer.write_u8(fields.len().try_into()?)?;
            writer.write_all(&fields)?;
            writer.write_u32::<BigEndian>(locked.data().len().try_into()?)?;
            writer.write_all(locked.data())?;
        }
    }
    Ok(())
}

pub(super) fn v5_secret_len(params: &SecretParams) -> usize {
    let mut out = Zeroizing::new(Vec::new());
    // What can't be written fails there; a length has no error to give.
    let _ = write_v5_secret(params, &mut *out);
    out.len()
}

/// Unlocks a version 5 secret key; where RFC 9580 differs, by the draft: the
/// password's key encrypts the secret itself (no HKDF), and the cipher and
/// mode are authenticated with the public key.
pub(super) fn unlock_v5(
    locked: &EncryptedSecretParams,
    password: &[u8],
    pub_key: &(impl KeyDetails + Serialize),
    secret_tag: Option<Tag>,
) -> Result<PlainSecretParams> {
    let mut secret = Zeroizing::new(locked.data().to_vec());
    match locked.string_to_key_params() {
        S2kParams::Cfb { sym_alg, s2k, iv } => {
            let key = derive(s2k, password, *sym_alg)?;
            sym_alg.decrypt_with_iv_regular(key.as_ref(), iv, &mut secret)?;
            let Some((plain, sha1)) = secret.split_last_chunk::<20>() else {
                bail!("locked secret key is too short");
            };
            let calculated = checksum::calculate_sha1([plain])?;
            ensure!(&calculated == sha1, "wrong password");
            read_v5_plain(pub_key.algorithm(), pub_key.public_params(), plain)
        }
        S2kParams::Aead {
            sym_alg,
            aead_mode,
            s2k,
            nonce,
        } => {
            let Some(tag) = secret_tag else {
                bail!("no secret_tag provided");
            };
            let key = derive(s2k, password, *sym_alg)?;
            let mut ad = vec![
                u8::from(tag) | 0xc0,
                u8::from(*sym_alg),
                u8::from(*aead_mode),
            ];
            pub_key.to_writer(&mut ad)?;
            let Some(nonce) = nonce.first_chunk::<15>() else {
                bail!("invalid OCB nonce");
            };
            let mut plain = bytes::BytesMut::from(&secret[..]);
            let opened = aead_mode
                .decrypt_in_place(sym_alg, key.as_ref(), nonce, &ad, &mut plain)
                .map_err(Into::into)
                .and_then(|()| read_v5_plain(pub_key.algorithm(), pub_key.public_params(), &plain));
            zeroize::Zeroize::zeroize(&mut plain[..]);
            opened
        }
        #[cfg(feature = "pqc")]
        params if super::gnupg_sexp::is_sexp(params) => {
            super::gnupg_sexp::unlock(pub_key.public_params(), &secret, password)
        }
        params => unsupported_err!("{:?} in a version 5 key", params),
    }
}

fn derive(s2k: &StringToKey, password: &[u8], alg: SymmetricKeyAlgorithm) -> Result<RawSessionKey> {
    match s2k {
        StringToKey::Salted { .. } | StringToKey::IteratedAndSalted { .. } => {
            s2k.derive_key(password, alg.key_size())
        }
        _ => unsupported_err!("S2K {:?} in a version 5 key", s2k),
    }
}
