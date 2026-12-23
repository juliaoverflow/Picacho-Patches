//! Ed25519 keys in the format of version 4 keys (`EdDSALegacy`) whose secret
//! starts with zero octets, as 1 in 256 does. An MPI has none in front, but
//! GnuPG keeps them, and its checksum of an unlocked secret covers them and
//! the bit count that goes with them.
//!
//! GnuPG 2.4.9 made the keys in `ed25519_leading_zeros/`, picked from 41,000:
//! `secret1` and `secret2` have one and two such octets, `subkey1` one in its
//! signing subkey, and `public1` and `public2` have them in the public point,
//! after its prefix. The locked copies have the password "1234", and each key
//! signed `note.txt`.

use pgp::{
    composed::{Deserializable, DetachedSignature, SignedPublicKey, SignedSecretKey},
    crypto::hash::HashAlgorithm,
    ser::Serialize,
    types::{KeyDetails, Password, SigningKey},
};

/// Each key, its fingerprint and its subkey's.
const KEYS: [(&str, &[&str]); 5] = [
    ("secret1", &["41cf394dc5f682767661e3e57dc73f8252b00aaf"]),
    ("secret2", &["558d30c82009f0e45bd8d0c1fba456738ff9ab80"]),
    (
        "subkey1",
        &[
            "dad307a320afea3328489bf3fbf7c2fedd65b66f",
            "6dd36cab12aa2902e020da914a5ce60e6b931f7e",
        ],
    ),
    ("public1", &["fcc2429ed0480bc72195ae2509a21e2330dcf957"]),
    ("public2", &["ad7651eb0146fdd0df458767e0941ae8349f97bf"]),
];
const LOCKED: [&str; 3] = ["secret1", "secret2", "subkey1"];

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("tests/ed25519_leading_zeros/{name}")).unwrap()
}

fn secret(name: &str) -> SignedSecretKey {
    let (key, _) = SignedSecretKey::from_string(&read(&format!("{name}.sec.asc"))).unwrap();
    key
}

fn remove_password(key: &mut SignedSecretKey, password: &Password) {
    key.primary_key.remove_password(password).unwrap();
    for subkey in &mut key.secret_subkeys {
        subkey.key.remove_password(password).unwrap();
    }
}

/// The key is `name`, with its fingerprints and bindings; it signs, and made
/// GnuPG's signature.
fn check(key: &SignedSecretKey, name: &str, password: &Password) {
    let (_, fingerprints) = KEYS.iter().find(|(n, _)| *n == name).unwrap();
    let mut found = vec![key.primary_key.fingerprint().to_string()];
    found.extend(
        key.secret_subkeys
            .iter()
            .map(|k| k.fingerprint().to_string()),
    );
    assert_eq!(&found, fingerprints);
    key.verify_bindings().unwrap();

    let public = key.to_public_key();
    let (exported, _) = SignedPublicKey::from_string(&read(&format!("{name}.pub.asc"))).unwrap();
    assert_eq!(public.to_bytes().unwrap(), exported.to_bytes().unwrap());
    let note = read("note.txt");
    let verifies = |signature: &DetachedSignature| {
        signature
            .verify(&public.primary_key, note.as_bytes())
            .is_ok()
            || public
                .public_subkeys
                .iter()
                .any(|k| signature.verify(&k.key, note.as_bytes()).is_ok())
    };
    let (by_gnupg, _) = DetachedSignature::from_string(&read(&format!("{name}.sig.asc"))).unwrap();
    assert!(verifies(&by_gnupg));
    let sign = |key: &dyn SigningKey| {
        DetachedSignature::sign_binary_data(
            &mut rand::rng(),
            &Box::new(key),
            password,
            HashAlgorithm::Sha256,
            note.as_bytes(),
        )
        .unwrap()
    };
    assert!(verifies(&sign(&key.primary_key)));
    for subkey in &key.secret_subkeys {
        assert!(verifies(&sign(&subkey.key)));
    }
}

#[test]
fn unlocked_keys_are_read_and_written() {
    for (name, _) in KEYS {
        let key = secret(name);
        check(&key, name, &Password::empty());

        // Written as an MPI has to be, which rPGP has always read, and GnuPG
        // reads too. Without zeros in front that's what GnuPG wrote.
        let bytes = key.to_bytes().unwrap();
        let again = SignedSecretKey::from_bytes(&bytes[..]).unwrap();
        check(&again, name, &Password::empty());
        assert_eq!(again.to_bytes().unwrap(), bytes);
        let mut original = Vec::new();
        let armored = read(&format!("{name}.sec.asc"));
        let mut armor = pgp::armor::Dearmor::new(armored.as_bytes());
        std::io::Read::read_to_end(&mut armor, &mut original).unwrap();
        let zeros = match name {
            "secret1" | "subkey1" => 1,
            "secret2" => 2,
            _ => 0,
        };
        assert_eq!(bytes.len(), original.len() - zeros, "{name}");
        assert_eq!(bytes == original, zeros == 0);
    }
}

#[test]
fn locked_keys_are_opened_and_locked_again() {
    let mut rng = rand::rng();
    let old = Password::from("1234");
    let new = Password::from("changed");
    for name in LOCKED {
        let unlocked = secret(name).to_bytes().unwrap();
        let mut key = secret(&format!("{name}.locked"));
        check(&key, name, &old);
        remove_password(&mut key, &old);
        assert_eq!(key.to_bytes().unwrap(), unlocked);

        key.primary_key.set_password(&mut rng, &new).unwrap();
        for subkey in &mut key.secret_subkeys {
            subkey.key.set_password(&mut rng, &new).unwrap();
        }
        let mut again = SignedSecretKey::from_bytes(&key.to_bytes().unwrap()[..]).unwrap();
        check(&again, name, &new);
        remove_password(&mut again, &new);
        assert_eq!(again.to_bytes().unwrap(), unlocked);
    }
}

/// The checksum still finds a secret that changed.
#[test]
fn a_wrong_checksum_is_an_error() {
    let mut data = secret("secret1").primary_key.to_bytes().unwrap();
    let header = pgp::packet::PacketHeader::new_fixed(
        pgp::types::Tag::SecretKey,
        data.len().try_into().unwrap(),
    );
    let read = |data: &[u8]| pgp::packet::SecretKey::try_from_reader(header, data);
    assert!(read(&data).is_ok());
    for back in 1..=33 {
        let at = data.len() - back;
        data[at] ^= 1;
        assert!(read(&data).is_err(), "{back}");
        data[at] ^= 1;
    }
}
