//! The crate's side of `run.sh`.
//!
//!   encrypt <public key> <file> <count> <output prefix>
//!       messages to each encryption subkey, with AES-128 and AES-256
//!   unlock <secret key> <password> <output>
//!       the key, without its password, as the crate writes it
//!   decrypt <secret key> <message>
//!       to standard output
use pgp::{
    composed::{
        DecryptionOptions, Deserializable, Message, MessageBuilder, SignedPublicKey,
        SignedSecretKey, TheRing,
    },
    crypto::sym::SymmetricKeyAlgorithm::{AES128, AES256},
    types::Password,
};
use std::fs::{read, write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["encrypt", key, file, count, prefix] => {
            let (key, _) = SignedPublicKey::from_reader_single(&read(key)?[..])?;
            let mut n = 0;
            for subkey in &key.public_subkeys {
                if !subkey.signatures[0].key_flags().encrypt_comms() {
                    continue;
                }
                for _ in 0..count.parse()? {
                    for cipher in [AES128, AES256] {
                        let mut rng = rand::rng();
                        let mut message =
                            MessageBuilder::from_bytes("", read(file)?).seipd_v1(&mut rng, cipher);
                        message.encrypt_to_key(&mut rng, &subkey.key)?;
                        n += 1;
                        write(format!("{prefix}.{n}"), message.to_vec(&mut rng)?)?;
                    }
                }
            }
        }
        ["unlock", key, password, out] => {
            let (mut key, _) = SignedSecretKey::from_reader_single(&read(key)?[..])?;
            key.verify_bindings()?;
            let password = Password::from(password);
            key.primary_key.remove_password(&password)?;
            for subkey in &mut key.secret_subkeys {
                subkey.key.remove_password(&password)?;
            }
            write(out, key.to_armored_string(Default::default())?)?;
        }
        ["decrypt", key, message] => {
            let (key, _) = SignedSecretKey::from_reader_single(&read(key)?[..])?;
            let none = Password::empty();
            let ring = TheRing {
                secret_keys: vec![&key],
                key_passwords: vec![&none],
                decrypt_options: DecryptionOptions::new().enable_gnupg_aead(),
                ..Default::default()
            };
            let message = read(message)?;
            let (message, _) = Message::from_bytes(&message[..])?.decrypt_the_ring(ring, true)?;
            let mut message = message.decompress()?;
            std::io::Write::write_all(&mut std::io::stdout(), &message.as_data_vec()?)?;
        }
        _ => return Err("see main.rs".into()),
    }
    Ok(())
}
