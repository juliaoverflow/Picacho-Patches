//! RSA secret keys whose primes don't fill whole 64-bit limbs: the numbers read
//! from them carry leading zero octets, which an MPI must not.
//!
//! The keys in `rsa_uneven_primes/` were written by rPGP 0.22.1.

use pgp::{
    composed::{Deserializable, DetachedSignature, SignedSecretKey},
    crypto::hash::HashAlgorithm,
    ser::Serialize,
    types::Password,
};

const SIZES: [u32; 3] = [2080, 3073, 4064];

fn load(name: String) -> SignedSecretKey {
    let (key, _) =
        SignedSecretKey::from_armor_file(format!("tests/rsa_uneven_primes/{name}.sec.asc"))
            .unwrap();
    key
}

fn remove_password(key: &mut SignedSecretKey, password: &Password) {
    key.primary_key.remove_password(password).unwrap();
    for subkey in &mut key.secret_subkeys {
        subkey.key.remove_password(password).unwrap();
    }
}

#[test]
fn unlocked_keys_are_written_as_read() {
    for bits in SIZES {
        let key = load(format!("rsa{bits}"));
        key.verify_bindings().unwrap();
        let bytes = key.to_bytes().unwrap();
        assert_eq!(bytes.len(), key.write_len());
        assert_eq!(SignedSecretKey::from_bytes(&bytes[..]).unwrap(), key);
        let armored =
            std::fs::read_to_string(format!("tests/rsa_uneven_primes/rsa{bits}.sec.asc")).unwrap();
        assert_eq!(key.to_armored_string(Default::default()).unwrap(), armored);
    }
}

#[test]
fn locked_keys_open_after_a_password_change() {
    let mut rng = rand::rng();
    let old = Password::from("password");
    let new = Password::from("changed");
    for bits in SIZES {
        let unlocked = load(format!("rsa{bits}")).to_bytes().unwrap();
        let mut key = load(format!("rsa{bits}.locked"));
        remove_password(&mut key, &old);
        assert_eq!(key.to_bytes().unwrap(), unlocked);

        key.primary_key.set_password(&mut rng, &new).unwrap();
        for subkey in &mut key.secret_subkeys {
            subkey.key.set_password(&mut rng, &new).unwrap();
        }
        let mut reread = SignedSecretKey::from_bytes(&key.to_bytes().unwrap()[..]).unwrap();
        let signature = DetachedSignature::sign_binary_data(
            &mut rng,
            &reread.primary_key,
            &new,
            HashAlgorithm::Sha256,
            &b"data"[..],
        )
        .unwrap();
        signature
            .verify(&reread.to_public_key(), &b"data"[..])
            .unwrap();
        remove_password(&mut reread, &new);
        assert_eq!(reread.to_bytes().unwrap(), unlocked);
    }
}
