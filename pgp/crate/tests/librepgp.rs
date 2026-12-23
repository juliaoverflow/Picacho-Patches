//! LibrePGP (draft-koch-librepgp-05), GnuPG's branch of OpenPGP: its version 5
//! keys, and what is made with them.
//!
//! The keys in `librepgp/` are throwaway ones GnuPG 2.4.9 (Vera, Zoe) and
//! 2.5.25 made; Walt's and Zoe's secret keys have the password "1234".
//! `vera-ocb.sec.asc` is Vera's, locked with OCB by a Python script after the
//! draft's section 5.5.3, as GnuPG doesn't write such keys.

use pgp::{
    composed::{Deserializable, SignedPublicKey, SignedSecretKey},
    ser::Serialize,
    types::{KeyDetails, KeyVersion, Password},
};

const PASSWORD: &str = "1234";
/// The fingerprints of each key and its subkeys, as GnuPG shows them.
const FINGERPRINTS: &[(&str, &[&str])] = &[
    (
        "vera",
        &[
            "778df7695a9f8aa9901efa8ac5cd4746e99f0317b8c4c02ea2085a999ee8e415",
            "1cd891e18096de1aaddedc44e1573268b30c72c0f5ae2f271414f772f37a67f7",
            "1d9e9d73aad0f9bc48c91e7c07a06d4fb0652984262f0b86e1476e7ff10383ca",
        ],
    ),
    (
        "walt",
        &[
            "ac26ec6647107911479fe49b336e50077a16a865212be6c65e7a32c6fc5b4f31",
            "087fa8f8aa67d67b5244c0f5657a917a7796fd31a3dd9afa64e7e48d73c4f08d",
        ],
    ),
    (
        "xena",
        &[
            "d85706adb865ced922e5b82f80272594539ed8b7bb72ed51c05dd43eee54b6bd",
            "9262da57a604368ee12d8557d809c749465d3889320b0e687e87903be4de7ce8",
            "1bb7c2dadcb3787c67cc5e014f7736b35f17fa731f2f462cf9918bf7950ccc0d",
            "1265ffaae1596d65b4990c5c956fcb19223256ebec7395c65ec5abb4ae703148",
        ],
    ),
    (
        "yuri",
        &[
            "2a8706ef6a79e0b615ed12975fd37967598a4353",
            "97119b62265304fa9c0c13e0cdcf8e9f146d4580afbc5e61a45c6085b1ab225d",
        ],
    ),
    (
        "zoe",
        &[
            "efab2156e7ff2b896cba31639f82ba5c262f62d1965c3a85e665da14a33be008",
            "858dc30559dcf021ca9af550cc8b55421433fce2eafed564ad23d0278e1649e4",
        ],
    ),
];

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("tests/librepgp/{name}.asc")).unwrap()
}

fn dearmored(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let armored = read(name);
    std::io::Read::read_to_end(&mut pgp::armor::Dearmor::new(armored.as_bytes()), &mut out)
        .unwrap();
    out
}

fn public(name: &str) -> SignedPublicKey {
    SignedPublicKey::from_string(&read(&format!("{name}.pub")))
        .unwrap()
        .0
}

fn secret(name: &str) -> SignedSecretKey {
    SignedSecretKey::from_string(&read(&format!("{name}.sec")))
        .unwrap()
        .0
}

fn unlock(key: &mut SignedSecretKey, password: &str) -> pgp::errors::Result<()> {
    let password = Password::from(password);
    key.primary_key.remove_password(&password)?;
    for subkey in &mut key.secret_subkeys {
        subkey.key.remove_password(&password)?;
    }
    Ok(())
}

#[test]
fn version_5_keys_are_read_verified_and_written_as_they_were() {
    for (name, fingerprints) in FINGERPRINTS {
        let key = public(name);
        key.verify_bindings().unwrap();
        let mut found = vec![key.fingerprint()];
        found.extend(key.public_subkeys.iter().map(|k| k.fingerprint()));
        let found: Vec<_> = found.iter().map(|f| f.to_string()).collect();
        assert_eq!(&found, fingerprints);
        for subkey in &key.public_subkeys {
            assert_eq!(subkey.version(), KeyVersion::V5);
            // The first octets, where version 4 has the last.
            let id = subkey.legacy_key_id().to_string();
            assert!(subkey.fingerprint().to_string().starts_with(&id));
        }

        let bytes = key.to_bytes().unwrap();
        assert!(bytes == dearmored(&format!("{name}.pub")), "{name}");

        let secret = secret(name);
        secret.verify_bindings().unwrap();
        assert!(secret.to_public_key() == key);
        let bytes = secret.to_bytes().unwrap();
        assert!(bytes == dearmored(&format!("{name}.sec")), "{name}");
        assert_eq!(bytes.len(), secret.write_len());
    }
}

/// GnuPG keeps the leading zeros of a secret key (Ed25519's) and of a
/// signature (Ed448's), which a multiprecision integer hasn't.
#[test]
fn leading_zeros_are_kept() {
    for name in ["zeros-ed25519", "zeros-ed448"] {
        let key = secret(name);
        key.verify_bindings().unwrap();
        assert!(key.to_bytes().unwrap() == dearmored(&format!("{name}.sec")));
    }
}

#[test]
fn locked_version_5_keys_open_with_their_password() {
    for name in ["walt", "zoe", "vera-ocb"] {
        let locked = secret(name);
        assert!(locked.primary_key.secret_params().is_encrypted());
        assert!(unlock(&mut locked.clone(), "wrong").is_err());
        assert!(unlock(&mut locked.clone(), "").is_err());

        let mut key = locked.clone();
        unlock(&mut key, PASSWORD).unwrap();
        assert!(!key.primary_key.secret_params().is_encrypted());
        assert!(key.to_public_key() == locked.to_public_key());
        // Stored unlocked and read again, it's the same key.
        let bytes = key.to_bytes().unwrap();
        let again = SignedSecretKey::from_bytes(&bytes[..]).unwrap();
        assert_eq!(again.to_bytes().unwrap(), bytes);
        assert!(again.primary_key.secret_params() == key.primary_key.secret_params());
        again.verify_bindings().unwrap();
        if name == "vera-ocb" {
            assert_eq!(key.to_bytes().unwrap(), dearmored("vera.sec"));
        }
    }
}

/// The body of the packet `at` in `data` (old format, two-octet length), and
/// where the next begins.
fn body(data: &[u8], at: usize) -> (std::ops::Range<usize>, usize) {
    let (start, len) = match data[at] & 3 {
        0 => (at + 2, usize::from(data[at + 1])),
        1 => (
            at + 3,
            usize::from(u16::from_be_bytes([data[at + 1], data[at + 2]])),
        ),
        _ => panic!("length type"),
    };
    (start..start + len, start + len)
}

#[test]
fn a_version_5_key_is_no_other_version() {
    let data = dearmored("vera.pub");
    let (packet, _) = body(&data, 0);
    for version in [2, 3, 4, 6, 7] {
        let mut changed = data.clone();
        changed[packet.start] = version;
        if let Ok(key) = SignedPublicKey::from_bytes(&changed[..]) {
            assert!(key.verify_bindings().is_err(), "{version}");
            assert_ne!(key.fingerprint(), public("vera").fingerprint());
        }
    }
    // The same key material in version 4 is another key, with another ID,
    // whose signatures aren't these.
    let mut v4 = data[packet.start..packet.start + 6].to_vec();
    v4[0] = 4;
    v4.extend_from_slice(&data[packet.start + 10..packet.end]);
    let mut changed = vec![0x98, v4.len() as u8];
    changed.extend(v4);
    changed.extend_from_slice(&data[packet.end..]);
    let key = SignedPublicKey::from_bytes(&changed[..]).unwrap();
    assert_eq!(key.version(), KeyVersion::V4);
    assert_eq!(key.public_params(), public("vera").public_params());
    assert_ne!(key.legacy_key_id(), public("vera").legacy_key_id());
    assert!(key.verify_bindings().is_err());
}

/// Every octet changed, and every length cut to: an error or a key whose
/// signatures don't check out, never a panic.
#[test]
fn damaged_version_5_keys_dont_pass() {
    for (name, _) in FINGERPRINTS {
        let whole = dearmored(&format!("{name}.pub"));
        let original = public(name);
        for at in 0..whole.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut damaged = whole.clone();
                damaged[at] ^= flip;
                let Ok(key) = SignedPublicKey::from_bytes(&damaged[..]) else {
                    continue;
                };
                // What isn't signed may change: how packets are framed, and
                // hints beside a signature. A user id or subkey may be gone.
                if key.verify_bindings().is_ok() {
                    assert_eq!(key.primary_key, original.primary_key);
                    for user in &key.details.users {
                        assert!(original.details.users.iter().any(|u| u.id == user.id));
                    }
                    for sub in &key.public_subkeys {
                        assert!(original.public_subkeys.iter().any(|s| s.key == sub.key));
                    }
                }
            }
            let _ = SignedPublicKey::from_bytes(&whole[..at]);
        }

        let whole = dearmored(&format!("{name}.sec"));
        for at in 0..whole.len() {
            let mut damaged = whole.clone();
            damaged[at] ^= 0x81;
            for data in [&damaged[..], &whole[..at]] {
                if let Ok(key) = SignedSecretKey::from_bytes(data) {
                    let _ = key.to_bytes();
                }
            }
        }
    }
}

/// Locked with OCB, neither the secret nor what it belongs to can change.
#[test]
fn damaged_ocb_protection_doesnt_open() {
    let whole = dearmored("vera-ocb.sec");
    let (packet, _) = body(&whole, 0);
    for at in packet {
        let mut damaged = whole.clone();
        damaged[at] ^= 1;
        if let Ok(mut key) = SignedSecretKey::from_bytes(&damaged[..]) {
            assert!(
                key.primary_key.remove_password(&PASSWORD.into()).is_err(),
                "{at}"
            );
        }
    }
}
