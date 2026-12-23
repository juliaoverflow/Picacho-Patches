//! LibrePGP (draft-koch-librepgp-05), GnuPG's branch of OpenPGP: its version 5
//! keys, and what is made with them.
//!
//! The keys in `librepgp/` are throwaway ones GnuPG 2.4.9 (Vera, Zoe) and
//! 2.5.25 made; Walt's and Zoe's secret keys have the password "1234".
//! `vera-ocb.sec.asc` is Vera's, locked with OCB by a Python script after the
//! draft's section 5.5.3, as GnuPG doesn't write such keys.
//!
//! Kim, Lou, Mia, Ned and Pia have Kyber subkeys, made by GnuPG 2.5.25; Kim's
//! and Pia's have the same password.

use pgp::{
    composed::{
        CleartextSignedMessage, DecryptionOptions, Deserializable, DetachedSignature, Message,
        MessageBuilder, SignedPublicKey, SignedSecretKey, TheRing,
    },
    crypto::sym::SymmetricKeyAlgorithm,
    packet::SignatureVersion,
    ser::Serialize,
    types::{KeyDetails, KeyVersion, Password, VerifyingKey},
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

const SIGNERS: [&str; 4] = ["vera", "walt", "xena", "zoe"];

/// Whether the key, or a subkey of it, made the only signature of `message`,
/// read to its end, and what it says.
fn check_inline(message: &[u8], key: &SignedPublicKey) -> pgp::errors::Result<Vec<u8>> {
    let mut message = Message::from_bytes(message)?;
    if message.is_compressed() {
        message = message.decompress()?;
    }
    let data = message.as_data_vec()?;
    let mut result = message.verify(&key.primary_key).map(|_| ());
    for subkey in &key.public_subkeys {
        if subkey.algorithm().can_sign() {
            result = result.or(message.verify(&subkey.key).map(|_| ()));
        }
    }
    result.map(|()| data)
}

fn verifies(signature: &pgp::packet::Signature, key: &SignedPublicKey, data: &[u8]) -> bool {
    signature.verify(&key.primary_key, data).is_ok()
        || key
            .public_subkeys
            .iter()
            .any(|k| signature.verify(&k.key, data).is_ok())
}

#[test]
fn version_5_signatures_over_documents_verify() {
    let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
    let mut changed = plan.clone();
    changed[0] ^= 1;
    for name in SIGNERS {
        let key = public(name);
        let other = public(if name == "vera" { "xena" } else { "vera" });
        for kind in ["binary", "text"] {
            let (signature, _) =
                DetachedSignature::from_string(&read(&format!("{name}.{kind}.sig"))).unwrap();
            let signature = signature.signature;
            assert_eq!(signature.version(), SignatureVersion::V5);
            assert!(verifies(&signature, &key, &plan), "{name} {kind}");
            assert!(!verifies(&signature, &key, &changed));
            assert!(!verifies(&signature, &other, &plan));
        }

        let armored = read(&format!("{name}.clear"));
        let (message, _) = CleartextSignedMessage::from_string(&armored).unwrap();
        let [signature] = message.signatures() else {
            panic!("one signature")
        };
        let text = message.signed_text();
        assert!(verifies(signature, &key, text.as_bytes()), "{name}");
        assert!(!verifies(signature, &other, text.as_bytes()));
        let (message, _) =
            CleartextSignedMessage::from_string(&armored.replace("noon", "dusk")).unwrap();
        let text = message.signed_text();
        assert!(!verifies(&message.signatures()[0], &key, text.as_bytes()));

        for kind in ["inline", "inline-text"] {
            let message = dearmored(&format!("{name}.{kind}"));
            let data = check_inline(&message, &key).unwrap();
            assert_eq!(
                String::from_utf8(data)
                    .unwrap()
                    .replace("\r\n", "\n")
                    .as_bytes(),
                plan
            );
            assert!(check_inline(&message, &other).is_err());
        }
    }
}

/// A version 5 signature covers the literal data's format, name and date, and
/// where it was made: over a file beside it, in a message or in the clear.
#[test]
fn version_5_signatures_cover_the_literal_data_header() {
    let key = public("vera");
    let message = dearmored("vera.inline");
    // One-pass signature (15 octets), then the literal data packet.
    let (literal, next) = body(&message, 15);
    assert_eq!(&message[literal.start..][..10], b"b\x08plan.txt");
    for at in literal.start..next {
        let mut changed = message.clone();
        changed[at] ^= 1;
        assert!(check_inline(&changed, &key).is_err(), "{at}");
    }

    // Taken out of the message, the signature isn't one over the file.
    let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
    let signature = DetachedSignature::from_bytes(&message[next..]).unwrap();
    assert!(!verifies(&signature.signature, &key, &plan));
    // Nor is the file's own one of a message's or a text's.
    let detached = dearmored("vera.binary.sig");
    let mut changed = message[..next].to_vec();
    changed.extend(&detached);
    assert!(check_inline(&changed, &key).is_err());
    let text = read("vera.clear");
    let swapped =
        text[..text.find("-----BEGIN PGP SIGNATURE").unwrap()].to_string() + &read("vera.text.sig");
    let (message, _) = CleartextSignedMessage::from_string(&swapped).unwrap();
    let text = message.signed_text();
    assert!(!verifies(&message.signatures()[0], &key, text.as_bytes()));
}

/// Signed by a version 4 key and a version 5 one: each made its own.
#[test]
fn version_4_and_5_signatures_on_one_message() {
    let armored = read("two.inline");
    let (message, _) = Message::from_string(&armored).unwrap();
    let mut message = message.decompress().unwrap();
    message.as_data_vec().unwrap();
    let (xena, yuri) = (public("xena"), public("yuri"));
    let made = |index, key: &dyn VerifyingKey| message.verify_nested_explicit(index, key).is_ok();
    assert!(made(0, &xena.primary_key) && !made(0, &yuri.primary_key));
    assert!(made(1, &yuri.primary_key) && !made(1, &xena.primary_key));
}

/// Every octet of a signature changed, and every length cut to: none passes,
/// but where only a hint beside the signature changed.
#[test]
fn damaged_version_5_signatures_dont_verify() {
    let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
    for name in SIGNERS {
        let key = public(name);
        let whole = dearmored(&format!("{name}.binary.sig"));
        let (packet, _) = body(&whole, 0);
        for at in packet.clone() {
            for flip in [0x01, 0x40, 0xff] {
                let mut damaged = whole.clone();
                damaged[at] ^= flip;
                let Ok(signature) = DetachedSignature::from_bytes(&damaged[..]) else {
                    continue;
                };
                let value = |s: &DetachedSignature| s.signature.signature().cloned();
                if verifies(&signature.signature, &key, &plan) {
                    // How long a number says it is, in bits, may be off.
                    let original = DetachedSignature::from_bytes(&whole[..]).unwrap();
                    assert_eq!(value(&signature), value(&original), "{name} {at}");
                }
            }
            if let Ok(signature) = DetachedSignature::from_bytes(&whole[..at]) {
                assert!(!verifies(&signature.signature, &key, &plan));
            }
        }
        // As another version's.
        for version in [3, 4, 6] {
            let mut changed = whole.clone();
            changed[packet.start] = version;
            if let Ok(signature) = DetachedSignature::from_bytes(&changed[..]) {
                assert!(!verifies(&signature.signature, &key, &plan));
            }
        }
        let message = dearmored(&format!("{name}.inline"));
        for at in 0..message.len() {
            let mut damaged = message.clone();
            damaged[at] ^= 0x41;
            let _ = check_inline(&damaged, &key);
            assert!(check_inline(&message[..at], &key).is_err());
        }
    }
}

fn unlocked(name: &str) -> SignedSecretKey {
    let mut key = secret(name);
    unlock(&mut key, PASSWORD).unwrap();
    key
}

/// `message` decrypted with `key`, and decompressed.
fn decrypt<'a>(message: &'a [u8], key: &SignedSecretKey) -> pgp::errors::Result<Message<'a>> {
    let password = Password::empty();
    let ring = TheRing {
        secret_keys: vec![key],
        key_passwords: vec![&password],
        decrypt_options: DecryptionOptions::new().enable_gnupg_aead(),
        ..Default::default()
    };
    let (message, _) = Message::from_bytes(message)?.decrypt_the_ring(ring, true)?;
    message.decompress()
}

const ENCRYPTED: [(&str, &str); 6] = [
    ("to-vera", "vera"),
    ("to-walt", "walt"),
    ("to-xena-1", "xena"),
    ("to-xena-2", "xena"),
    ("to-xena-3", "xena"),
    ("to-yuri", "yuri"),
];

/// ECDH over the curves GnuPG has (but Brainpool's P-512) and RSA, for version 5
/// subkeys of version 4 and 5 keys.
#[test]
fn messages_to_version_5_keys_decrypt() {
    let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
    let all = ["vera", "walt", "xena", "yuri", "zoe"].map(|name| ("to-all", name));
    let more = [("to-hidden", "vera"), ("to-zoe", "zoe")];
    for (file, name) in ENCRYPTED.into_iter().chain(all).chain(more) {
        let message = dearmored(file);
        let mut opened = decrypt(&message, &unlocked(name)).unwrap();
        assert_eq!(opened.as_data_vec().unwrap(), plan, "{file} {name}");
        if file == "to-vera" || file == "to-walt" {
            let key = public(name);
            assert!(
                opened.verify(&key.primary_key).is_ok()
                    || key
                        .public_subkeys
                        .iter()
                        .any(|k| opened.verify(&k.key).is_ok())
            );
        }
        let other = if name == "yuri" { "walt" } else { "yuri" };
        if file != "to-all" {
            assert!(decrypt(&message, &unlocked(other)).is_err());
        }
    }
}

/// The session key's packet changed or cut, or saying another key's ID.
#[test]
fn damaged_session_keys_dont_decrypt() {
    for (file, name) in ENCRYPTED {
        let whole = dearmored(file);
        let key = unlocked(name);
        let (packet, next) = body(&whole, 0);
        let point = packet.start + 10;
        for at in packet.start..next {
            for flip in [0x01, 0x80] {
                let mut damaged = whole.clone();
                damaged[at] ^= flip;
                if decrypt(&damaged, &key).is_ok() {
                    // How many bits long a point is, and X25519's prefix and top bit,
                    // say nothing.
                    assert!([0, 1, 2, 34].contains(&(at - point)), "{file} {at}");
                }
            }
            assert!(decrypt(&whole[..at], &key).is_err());
        }

        // Taken for a message to a key with another ID, version 4 or 5.
        for other in ["yuri", "vera", "walt"].into_iter().filter(|o| *o != name) {
            let other = unlocked(other);
            let mut changed = whole.clone();
            changed[packet.start + 1..][..8]
                .copy_from_slice(other.secret_subkeys[0].legacy_key_id().as_ref());
            assert!(decrypt(&changed, &other).is_err());
        }
    }
}

/// The plan as OpenPGP has it for every key (a version 3 session key packet and
/// SEIPD version 1), but for what only the recipient's subkey takes. GnuPG
/// 2.4.9 and 2.5.25 decrypt the same.
fn encrypt(keys: &[&pgp::packet::PublicSubkey], sym_alg: SymmetricKeyAlgorithm) -> Vec<u8> {
    let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
    let mut rng = rand::rng();
    let mut builder = MessageBuilder::from_bytes("", plan).seipd_v1(&mut rng, sym_alg);
    for key in keys {
        builder.encrypt_to_key(&mut rng, key).unwrap();
    }
    builder.to_vec(&mut rng).unwrap()
}

/// Encrypts to each encryption subkey of `names` and to all, and decrypts.
fn encrypt_to(names: &[&str], secret: impl Fn(&str) -> SignedSecretKey) {
    let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
    let keys: Vec<_> = names.iter().map(|name| public(name)).collect();
    let mut all = Vec::new();
    for (key, name) in keys.iter().zip(names) {
        for subkey in &key.public_subkeys {
            if !subkey.signatures[0].key_flags().encrypt_comms() {
                continue;
            }
            all.push(&subkey.key);
            for sym_alg in [SymmetricKeyAlgorithm::AES128, SymmetricKeyAlgorithm::AES256] {
                let message = encrypt(&[&subkey.key], sym_alg);
                let mut opened = decrypt(&message, &secret(name)).unwrap();
                assert_eq!(opened.as_data_vec().unwrap(), plan, "{name}");
            }
            // Only GnuPG's own version 3 packets, not RFC 9580's.
            let session_key = SymmetricKeyAlgorithm::AES256.new_session_key(&mut rand::rng());
            let v6 = pgp::packet::PublicKeyEncryptedSessionKey::from_session_key_v6(
                &mut rand::rng(),
                &session_key,
                &subkey.key,
                false,
            );
            assert_eq!(v6.is_err(), subkey.version() == KeyVersion::V5);
        }
    }
    let message = encrypt(&all, SymmetricKeyAlgorithm::AES256);
    for name in names {
        let mut opened = decrypt(&message, &secret(name)).unwrap();
        assert_eq!(opened.as_data_vec().unwrap(), plan, "{name}");
    }
}

#[test]
fn messages_encrypted_to_version_5_keys_decrypt() {
    encrypt_to(&["vera", "walt", "xena", "yuri", "zoe"], unlocked);
}

/// Nor is anything encrypted to a key whose ECDH parameters aren't its curve's.
#[test]
fn other_ecdh_parameters_arent_encrypted_to() {
    let key = public("walt");
    let mut subkey = key.public_subkeys[0].key.to_bytes().unwrap();
    let kdf = subkey.len() - 2;
    assert_eq!(subkey[kdf..], [10, 9]); // SHA-512, AES-256
    for (at, value) in [(kdf, 8), (kdf + 1, 7)] {
        let intact = std::mem::replace(&mut subkey[at], value);
        let header = pgp::packet::PacketHeader::new_fixed(
            pgp::types::Tag::PublicSubkey,
            subkey.len() as u32,
        );
        let key = pgp::packet::PublicSubkey::try_from_reader(header, &subkey[..]).unwrap();
        let mut rng = rand::rng();
        let mut builder = MessageBuilder::from_bytes("", &b"plan"[..])
            .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
        assert!(builder.encrypt_to_key(&mut rng, &key).is_err());
        subkey[at] = intact;
    }
}

#[cfg(feature = "pqc")]
mod kyber {
    use super::*;
    use pgp::{
        crypto::public_key::PublicKeyAlgorithm,
        types::{PublicParams, SecretParams},
    };

    const FINGERPRINTS: &[(&str, &[&str])] = &[
        (
            "kim",
            &[
                "3f3be62001f50a40d0cc2f44fcc713b474fee759",
                "23ba122b08019bec7fb1c11f3b0b1be1c951f14bbf6cf447dc4ebb9f00f184b7",
            ],
        ),
        (
            "lou",
            &[
                "64fb3260a1a86708fd8fbdcf7620a3ac16bf8ef1a8f620f804327c9ed414a319",
                "b247f333ac12dc0a149d1988e0eb2499c4c5b0a40f21a541dc58763f5a6ba58d",
            ],
        ),
        (
            "mia",
            &[
                "d527031b4018080fd40a9e7e1f4ee7c4ce063128",
                "c7bd17685d4e2562bca7930b8ddaa456a75802b8",
                "417c063893dd601e7b1103247ebb1a9bc54cd4b9d100070e1ef65dae9e7259fa",
            ],
        ),
        (
            "pia",
            &[
                "701c075b515d9e0f6f50ca2f152a938949258598262f493bc499de8628b8e497",
                "e81f1b08d97a98caf7a5d637779b4fa7da79091c0650d18dfc6c3cc7705e133b",
            ],
        ),
        (
            "ned",
            &[
                "ec359bc11da9e63d659bb9ff050e436950f5a033",
                "15e768856aa3307ef1b2bef5d9bead26a30b5fbd19146244a5faa52e71196d37",
            ],
        ),
    ];

    /// The secret key, unlocked if it's locked.
    fn opened(name: &str) -> SignedSecretKey {
        let mut key = secret(name);
        let password = Password::from(PASSWORD);
        key.primary_key.remove_password(&password).unwrap();
        for subkey in &mut key.secret_subkeys {
            subkey.key.remove_password(&password).unwrap();
        }
        key
    }

    #[test]
    fn keys_are_read_verified_and_written() {
        for (name, fingerprints) in FINGERPRINTS {
            let key = public(name);
            key.verify_bindings().unwrap();
            let mut found = vec![key.fingerprint().to_string()];
            found.extend(
                key.public_subkeys
                    .iter()
                    .map(|k| k.fingerprint().to_string()),
            );
            assert_eq!(&found, fingerprints);
            assert!(key.to_bytes().unwrap() == dearmored(&format!("{name}.pub")));

            let subkey = key.public_subkeys.last().unwrap();
            assert_eq!(subkey.algorithm(), PublicKeyAlgorithm::Kyber);
            let PublicParams::Kyber(params) = subkey.public_params() else {
                panic!("Kyber")
            };
            // Ned's has Brainpool P-512, which is kept but can't be used.
            assert_eq!(params.is_supported(), *name != "ned");

            let secret = secret(name);
            secret.verify_bindings().unwrap();
            assert!(secret.to_public_key() == key);
            // GnuPG's S-expressions: a locked one is written as it was.
            let locked = ["kim", "pia"].contains(name);
            let subkey = &secret.secret_subkeys.last().unwrap().key;
            assert_eq!(subkey.secret_params().is_encrypted(), locked);
            if locked {
                assert!(secret.to_bytes().unwrap() == dearmored(&format!("{name}.sec")));
                assert!(unlock(&mut secret.clone(), "wrong").is_err());
                assert!(unlock(&mut secret.clone(), "").is_err());
            }
            // Stored unlocked and read again, it's the same key.
            let key = opened(name);
            let bytes = key.to_bytes().unwrap();
            let again = SignedSecretKey::from_bytes(&bytes[..]).unwrap();
            assert!(again.to_bytes().unwrap() == bytes);
            for (a, b) in again.secret_subkeys.iter().zip(&key.secret_subkeys) {
                assert!(matches!(a.secret_params(), SecretParams::Plain(_)));
                assert!(a.secret_params() == b.secret_params());
            }
        }
    }

    const ENCRYPTED: [(&str, &str); 6] = [
        ("to-kim-1", "kim"),
        ("to-kim-aes128", "kim"),
        ("to-lou-1", "lou"),
        ("to-mia-1", "mia"),
        ("to-mia-2", "mia"),
        ("to-pia-1", "pia"),
    ];

    #[test]
    fn messages_encrypted_to_it_decrypt() {
        encrypt_to(&["kim", "lou", "mia", "pia"], opened);
        let ned = public("ned");
        let mut rng = rand::rng();
        let mut builder = MessageBuilder::from_bytes("", &b"plan"[..])
            .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
        assert!(
            builder
                .encrypt_to_key(&mut rng, &ned.public_subkeys[0].key)
                .is_err()
        );
    }

    /// ML-KEM-768 with X25519 and Brainpool P-256, ML-KEM-1024 with X448 and
    /// Brainpool P-384; alone and beside other recipients.
    #[test]
    fn messages_decrypt() {
        let plan = std::fs::read("tests/librepgp/plan.txt").unwrap();
        let all = ["kim", "lou", "mia", "pia", "yuri"].map(|name| ("to-kyber-all", name));
        for (file, name) in ENCRYPTED.into_iter().chain(all) {
            let message = dearmored(file);
            let mut message = decrypt(&message, &opened(name)).unwrap();
            assert_eq!(message.as_data_vec().unwrap(), plan, "{file} {name}");
            let ned = opened("ned");
            assert!(decrypt(&dearmored(file), &ned).is_err());
        }
    }

    #[test]
    fn damaged_session_keys_dont_decrypt() {
        for (file, name) in ENCRYPTED {
            if file == "to-mia-1" {
                continue; // not Kyber
            }
            let whole = dearmored(file);
            let key = opened(name);
            let (packet, next) = body(&whole, 0);
            let point = packet.start + 10;
            for at in packet.start..next {
                let mut damaged = whole.clone();
                damaged[at] ^= 0x80;
                // The count of the point's bits may be off by some; X25519's top
                // bit isn't used, but the key derived covers it.
                assert!(
                    decrypt(&damaged, &key).is_err() || at - point < 2,
                    "{file} {at}"
                );
                if at % 7 == 0 {
                    assert!(decrypt(&whole[..at], &key).is_err());
                }
            }

            // Another key's ID: Kyber with other curves, ECDH, version 4.
            for other in ["kim", "lou", "mia", "pia", "ned", "yuri"] {
                if other == name {
                    continue;
                }
                for subkey in &opened(other).secret_subkeys {
                    let mut changed = whole.clone();
                    changed[packet.start + 1..][..8]
                        .copy_from_slice(subkey.legacy_key_id().as_ref());
                    assert!(decrypt(&changed, &opened(other)).is_err());
                }
            }
        }
    }

    /// A changed key is another key or none, whose bindings or parts don't fit.
    #[test]
    fn damaged_keys_dont_pass() {
        for name in ["lou", "mia", "kim"] {
            let whole = dearmored(&format!("{name}.sec"));
            let original = opened(name);
            for at in 0..whole.len() {
                let mut damaged = whole.clone();
                damaged[at] ^= 0x01;
                let Ok(mut key) = SignedSecretKey::from_bytes(&damaged[..]) else {
                    continue;
                };
                let password = Password::from(PASSWORD);
                let Some(subkey) = key.secret_subkeys.last_mut() else {
                    continue;
                };
                // Locked, each try is slow.
                if name == "kim" && at % 499 != 0 {
                    continue;
                }
                if subkey.key.remove_password(&password).is_ok()
                    && subkey.algorithm() == PublicKeyAlgorithm::Kyber
                    && key.verify_bindings().is_ok()
                {
                    // Of the secret part that alone may differ, in bits X448 and
                    // X25519 don't use, and in what ML-KEM's hash doesn't cover.
                    let subkey = &key.secret_subkeys.last().unwrap().key;
                    let intact = &original.secret_subkeys.last().unwrap().key;
                    assert!(subkey.public_params() == intact.public_params(), "{at}");
                }
            }
            for at in (0..whole.len()).step_by(5) {
                let _ = SignedSecretKey::from_bytes(&whole[..at]);
            }
        }
    }

    /// The algorithm is LibrePGP's in version 5 keys alone.
    #[test]
    fn other_versions_dont_know_it() {
        let data = dearmored("lou.pub");
        let mut at = 0;
        let packet = loop {
            let (packet, next) = body(&data, at);
            if data[packet.start + 5] == 8 && data[packet.start] == 5 {
                break packet;
            }
            at = next;
        };
        for version in [4, 6] {
            let mut subkey = data[packet.clone()].to_vec();
            subkey[0] = version;
            let header = pgp::packet::PacketHeader::new_fixed(
                pgp::types::Tag::PublicSubkey,
                subkey.len() as u32,
            );
            let key = pgp::packet::PublicSubkey::try_from_reader(header, &subkey[..]).unwrap();
            assert!(matches!(key.public_params(), PublicParams::Unknown { .. }));
        }
    }
}
