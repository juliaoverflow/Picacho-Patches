//! The form in which GnuPG exports Kyber secret keys: the S-expressions its
//! agent keeps, both the key's parts each locked on its own
//! (`agent/keyformat.txt` in GnuPG's sources). In the packet the S2K usage 255
//! and GnuPG's S2K extension 3 ("mode 1003") say so.
//!
//! Only composite keys are read, and of the ways to lock one only the OCB mode
//! GnuPG has used since 2.3.

use aes::Aes128;
use ocb3::{
    KeyInit, Ocb3,
    aead::{AeadInOut, consts::U12},
};
use zeroize::Zeroizing;

use crate::{
    crypto::{
        hash::HashAlgorithm,
        librepgp_kyber::{KyberPublicParams, SecretKey},
        sym::SymmetricKeyAlgorithm,
    },
    errors::{Result, bail, ensure, format_err, unsupported_err},
    types::{PlainSecretParams, PublicParams, S2kParams, StringToKey},
};

/// GnuPG's S2K extension 3, after the S2K type (101).
const EXTENSION: &[u8] = b"\0GNU\x03";

/// The S2K parameters that say an S-expression follows.
pub(super) fn is_sexp(params: &S2kParams) -> bool {
    matches!(
        params,
        S2kParams::MalleableCfb { sym_alg: SymmetricKeyAlgorithm::Plaintext, s2k: StringToKey::Private { typ: 101, unknown }, iv }
            if unknown == EXTENSION && iv.is_empty()
    )
}

/// The key, if it isn't locked; `None` if it is.
pub(super) fn read_unlocked(
    public: &PublicParams,
    data: &[u8],
) -> Result<Option<PlainSecretParams>> {
    let (_, [ecdh, ml_kem]) = parts(public, data)?;
    if ecdh.is_locked() || ml_kem.is_locked() {
        return Ok(None);
    }
    unlock(public, data, &[]).map(Some)
}

pub(super) fn unlock(
    public: &PublicParams,
    data: &[u8],
    password: &[u8],
) -> Result<PlainSecretParams> {
    let (public, [ecdh, ml_kem]) = parts(public, data)?;
    let scalar = ecdh.secret(b"d", password)?;
    let ml_kem = ml_kem.secret(b"s", password)?;
    Ok(PlainSecretParams::Kyber(SecretKey::from_parts(
        &scalar, &ml_kem, public,
    )?))
}

fn parts<'a, 'p>(
    public: &'p PublicParams,
    data: &'a [u8],
) -> Result<(&'p KyberPublicParams, [Key<'a>; 2])> {
    let PublicParams::Kyber(public) = public else {
        unsupported_err!("GnuPG's S-expressions for other keys than Kyber's");
    };
    let mut rest = data;
    let key = List::read(&mut rest, 0)?;
    ensure!(rest.is_empty(), "data after the S-expression");
    let (Some(b"composite-key"), [_, Item::List(ecdh), Item::List(ml_kem)]) =
        (key.name(), &key.items[..])
    else {
        bail!("not a composite key");
    };
    Ok((public, [Key::new(ecdh)?, Key::new(ml_kem)?]))
}

/// `key` as GnuPG exports it unlocked, after the S2K usage; GnuPG 2.5.25 can't read the draft's own
/// form, whose ML-KEM secret is over its limit for such a field. `None` where the curve is one that
/// isn't supported.
pub(super) fn write(key: &SecretKey) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let public = key.public();
    let Some((curve, point)) = public.gnupg_curve() else {
        return Ok(None);
    };
    let (scalar, ml_kem) = key.parts()?;
    let ml_kem_public = public.ml_kem();
    let name: &[u8] = match ml_kem_public.len() {
        1184 => b"kyber768",
        _ => b"kyber1024",
    };
    let mut out = Zeroizing::new(Vec::with_capacity(ml_kem.len() + ml_kem_public.len() + 512));
    let mut atom = |before: &str, octets: &[u8]| {
        out.extend_from_slice(before.as_bytes());
        out.extend_from_slice(format!("{}:", octets.len()).as_bytes());
        out.extend_from_slice(octets);
    };
    atom(
        "(13:composite-key(11:private-key(3:ecc(5:curve",
        curve.as_bytes(),
    );
    if curve == "Curve25519" {
        atom(")(5:flags", b"djb-tweak");
    }
    atom(")(1:q", &point);
    atom(")(1:d", scalar);
    atom(")))(11:private-key(", name);
    atom("(1:p", ml_kem_public);
    atom(")(1:s", ml_kem);
    out.extend_from_slice(b"))))");
    Ok(Some(out))
}

/// The S2K usage, the fields after it and their count that say an S-expression follows.
pub(super) const HEADER: [u8; 9] = [255, 7, 0, 101, 0, b'G', b'N', b'U', 3];

/// A canonical S-expression: `(3:abc(1:d2:xy))`.
#[derive(Clone)]
struct List<'a> {
    /// As it stands, its brackets included.
    raw: &'a [u8],
    /// How much was left to read where it starts.
    left: usize,
    items: Vec<Item<'a>>,
}

#[derive(Clone)]
enum Item<'a> {
    Atom(&'a [u8]),
    List(List<'a>),
}

impl<'a> List<'a> {
    fn read(i: &mut &'a [u8], depth: usize) -> Result<Self> {
        let invalid = || format_err!("invalid S-expression");
        ensure!(depth < 8, "S-expression too deep");
        let start = *i;
        *i = start.strip_prefix(b"(").ok_or_else(invalid)?;
        let mut items = Vec::new();
        loop {
            if i.starts_with(b"(") {
                items.push(Item::List(List::read(i, depth + 1)?));
            } else if let Some(rest) = i.strip_prefix(b")") {
                *i = rest;
                let len = start.len() - rest.len();
                return Ok(Self {
                    raw: start.get(..len).ok_or_else(invalid)?,
                    left: start.len(),
                    items,
                });
            } else {
                let colon = i.iter().position(|c| *c == b':').ok_or_else(invalid)?;
                let (digits, rest) = i.split_at_checked(colon).ok_or_else(invalid)?;
                let rest = rest.strip_prefix(b":").ok_or_else(invalid)?;
                let len = usize::try_from(number(digits)?)?;
                let (atom, rest) = rest.split_at_checked(len).ok_or_else(invalid)?;
                items.push(Item::Atom(atom));
                *i = rest;
            }
        }
    }

    fn name(&self) -> Option<&'a [u8]> {
        match self.items.first() {
            Some(Item::Atom(name)) => Some(name),
            _ => None,
        }
    }

    fn list(&self, name: &[u8]) -> Option<&List<'a>> {
        self.items.iter().find_map(|item| match item {
            Item::List(list) if list.name() == Some(name) => Some(list),
            _ => None,
        })
    }

    /// The value of `(name value)` in it.
    fn value(&self, name: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        match self.list(name).map(|list| &list.items[..]) {
            Some([_, Item::Atom(value)]) => Ok(Zeroizing::new(value.to_vec())),
            _ => bail!("secret value missing"),
        }
    }
}

fn number(digits: &[u8]) -> Result<u32> {
    std::str::from_utf8(digits)
        .ok()
        .filter(|digits| digits.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(|| format_err!("invalid number"))
}

/// One part of a composite key: `(private-key (ALGORITHM (NAME VALUE)...))`, or
/// `(protected-private-key ...)`, whose secret values are in a `(protected ...)`.
struct Key<'a> {
    params: List<'a>,
    protected: Option<List<'a>>,
}

impl<'a> Key<'a> {
    fn new(key: &List<'a>) -> Result<Self> {
        let Some(Item::List(params)) = key.items.get(1) else {
            bail!("not a private key");
        };
        let protected = match key.name() {
            Some(b"private-key") => None,
            Some(b"protected-private-key") => match params.list(b"protected") {
                Some(protected) => Some(protected.clone()),
                None => bail!("locked key without its lock"),
            },
            // A key on a card, say.
            _ => unsupported_err!("a Kyber key kept elsewhere"),
        };
        Ok(Self {
            params: params.clone(),
            protected,
        })
    }

    fn is_locked(&self) -> bool {
        self.protected.is_some()
    }

    fn secret(&self, name: &[u8], password: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let Some(protected) = &self.protected else {
            return self.params.value(name);
        };
        let [
            _,
            Item::Atom(b"openpgp-s2k3-ocb-aes"),
            Item::List(lock),
            Item::Atom(data),
        ] = &protected.items[..]
        else {
            unsupported_err!("the way a Kyber key is locked");
        };
        let [Item::List(s2k), Item::Atom(nonce)] = &lock.items[..] else {
            bail!("invalid lock of a Kyber key");
        };
        let [Item::Atom(b"sha1"), Item::Atom(salt), Item::Atom(count)] = &s2k.items[..] else {
            bail!("invalid S2K of a Kyber key");
        };
        let key = derive(password, salt, number(count)?)?;
        let cipher = Ocb3::<Aes128, U12>::new_from_slice(&key)
            .map_err(|_| format_err!("invalid key length"))?;
        let nonce = (*nonce)
            .try_into()
            .map_err(|_| format_err!("invalid nonce of a Kyber key"))?;
        // The rest of the parameters is authenticated.
        let whole = self.params.raw;
        let at = self.params.left - protected.left;
        let (Some(before), Some(after)) = (whole.get(..at), whole.get(at + protected.raw.len()..))
        else {
            bail!("invalid lock of a Kyber key");
        };
        let authenticated = [before, after].concat();
        let Some((data, tag)) = data.split_last_chunk::<16>() else {
            bail!("locked secret is too short");
        };
        let mut opened = Zeroizing::new(data.to_vec());
        cipher
            .decrypt_inout_detached(nonce, &authenticated, (&mut opened[..]).into(), tag.into())
            .map_err(|_| format_err!("wrong password"))?;
        // Twice in brackets; padding may follow.
        let outer = List::read(&mut &opened[..], 0)?;
        match &outer.items[..] {
            [Item::List(values), ..] => values.value(name),
            _ => bail!("invalid locked secret"),
        }
    }
}

/// OpenPGP's iterated and salted S2K with SHA-1, for an AES-128 key; but the count is a plain
/// number, as GnuPG measures it, and only below 256 the coded one.
fn derive(password: &[u8], salt: &[u8], count: u32) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(!password.is_empty(), "password needed");
    let count = match count {
        coded @ 0..=255 => (16 + (coded & 15)) << ((coded >> 4) + 6),
        count => count,
    };
    ensure!(
        salt.len() == 8 && (65536..=1 << 31).contains(&count),
        "invalid S2K of a Kyber key"
    );
    let block = Zeroizing::new([salt, password].concat().repeat(64));
    let mut hash = HashAlgorithm::Sha1.new_hasher()?;
    let mut left = (count as usize).max(salt.len() + password.len());
    while left > 0 {
        let part = block.get(..left).unwrap_or(&block);
        hash.update(part);
        left -= part.len();
    }
    let mut key = Zeroizing::new(hash.finalize().to_vec());
    key.truncate(16);
    Ok(key)
}
