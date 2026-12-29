//! Public key packets made by hand, with parameters of lengths that no program writes: none of
//! them may panic, whether it's read, or used to verify or encrypt.
//!
//! `ODD_FUZZ_SECONDS=600 cargo test --release --test odd_lengths -- --ignored` goes on with
//! random lengths and contents.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    time::{Duration, Instant},
};

use pgp::{
    crypto::{ecc_curve::ECCCurve, hash::HashAlgorithm},
    packet::{Packet, PacketParser},
    types::{EncryptionKey, EskType, Mpi, SignatureBytes, VerifyingKey},
};
use rand::{Rng, RngExt, SeedableRng, rngs::ChaCha8Rng};

fn mpi(value: &[u8]) -> Vec<u8> {
    let value = &value[value.iter().take_while(|&&b| b == 0).count()..];
    let bits = match value.first() {
        Some(first) => value.len() * 8 - first.leading_zeros() as usize,
        None => 0,
    };
    let mut out = (bits as u16).to_be_bytes().to_vec();
    out.extend_from_slice(value);
    out
}

/// A version 4 public key packet.
fn packet(algorithm: u8, material: &[u8]) -> Vec<u8> {
    let mut body = vec![4u8, 0x60, 0, 0, 0, algorithm];
    body.extend_from_slice(material);
    let mut out = vec![0xC0 | 6, 0xff];
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

/// Reads the packet and, if that works, uses the key.
fn exercise(data: &[u8], signature_lengths: &[usize]) -> bool {
    let mut read = false;
    for packet in PacketParser::new(data) {
        let Ok(Packet::PublicKey(key)) = packet else {
            continue;
        };
        read = true;
        for &len in signature_lengths {
            let value = Mpi::from_slice(&vec![1u8; len]);
            for sig in [
                SignatureBytes::Mpis(vec![value.clone()]),
                SignatureBytes::Mpis(vec![value.clone(), value.clone()]),
                SignatureBytes::Native(vec![1u8; len].into()),
            ] {
                for hash in [HashAlgorithm::Sha256, HashAlgorithm::Sha512] {
                    let hashed = vec![7u8; hash.digest_size().unwrap_or(32)];
                    let _ = key.verify(hash, &hashed, &sig);
                }
            }
        }
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let _ = key.encrypt(&mut rng, &[9u8; 35], EskType::V3_4);
    }
    read
}

/// Whether the key was read, or what panicked.
fn run(algorithm: u8, material: &[u8]) -> Result<bool, String> {
    let data = packet(algorithm, material);
    catch_unwind(AssertUnwindSafe(|| exercise(&data, &[0, 1, 20, 32, 33, 66, 257]))).map_err(|_| {
        format!(
            "algorithm {algorithm}, {} octets of material",
            material.len()
        )
    })
}

/// DSA over `p = 2^bits - 1`, where 2 has order `bits`: with `q = bits << 200`, `g = 2` and
/// `y = 2` pass every check, and are far shorter than `p`.
fn dsa(p_octets: usize, g: &[u8], y: &[u8]) -> Vec<u8> {
    let bits = (p_octets * 8) as u64;
    let mut q = bits.to_be_bytes().to_vec();
    q.extend([0u8; 25]);
    [mpi(&vec![0xff; p_octets]), mpi(&q), mpi(g), mpi(y)].concat()
}

#[test]
fn dsa_keys_with_short_g_and_y_are_read_and_used() {
    // Lengths that aren't whole limbs too.
    for p_octets in [128, 129, 255, 256, 384, 385, 512] {
        let mut long = vec![0u8; p_octets];
        long[0] = 0x40; // 2^(8 * p_octets - 2), a power of 2 as long as p
        for (g, y) in [
            (&[2u8][..], &[2u8][..]),
            (&[2], &long),
            (&long, &[2]),
            (&[4], &[2]),
        ] {
            let read = run(17, &dsa(p_octets, g, y)).expect("no panic");
            // A power of 2 has an order that divides `bits`, so each of these is a key.
            assert!(read, "p of {p_octets} octets");
        }
    }
}

#[test]
fn a_dsa_p_too_short_for_q_is_refused() {
    // 2 has order 168 modulo 2^168 - 1, and `q` is a multiple of that longer
    // than half of `p`: verifying would overflow.
    // 168 << 153: 161 bits.
    let mut q = vec![0x01, 0x50];
    q.extend([0; 19]);
    let material = [
        mpi(&[0xff; 21]),
        mpi(&q),
        mpi(&[2]),
        mpi(&[2]),
    ]
    .concat();
    assert_eq!(run(17, &material), Ok(false));

    // `p` shorter than `q` itself: checking a signature by it panics.
    let mut q = vec![0x80];
    q.extend([0; 19]);
    let mut less = vec![0xff; 8];
    less[7] = 0xfe;
    let material = [mpi(&[0xff; 8]), mpi(&q), mpi(&less), mpi(&less)].concat();
    assert_eq!(run(17, &material), Ok(false));
}

#[test]
fn keys_with_parameters_of_any_length_dont_panic() {
    const LENGTHS: [usize; 12] = [0, 1, 2, 7, 8, 9, 31, 32, 33, 65, 133, 257];
    let value = |len: usize, first: u8| {
        let mut v = vec![0x5b; len];
        if let Some(octet) = v.first_mut() {
            *octet = first;
        }
        if len > 1 {
            v[len - 1] |= 1;
        }
        mpi(&v)
    };
    let mut panics = Vec::new();
    let mut note = |result: Result<bool, String>| panics.extend(result.err());

    for a in LENGTHS {
        for b in LENGTHS {
            // RSA: n and e.
            note(run(1, &[value(a, 0xc1), value(b, 0x01)].concat()));
            // Elgamal and DSA: p, (q,) g, y.
            note(run(20, &[value(a, 0xc1), value(b, 2), value(b, 2)].concat()));
            for c in [0, 1, 32, 257] {
                let material = [value(a, 0xc1), value(b, 0x81), value(c, 2), value(c, 2)].concat();
                note(run(17, &material));
            }
        }
    }
    // ECDSA, EdDSA and ECDH over every curve, with points of every length and prefix.
    let curves = [
        ECCCurve::Curve25519Legacy,
        ECCCurve::Ed25519Legacy,
        ECCCurve::P256,
        ECCCurve::P384,
        ECCCurve::P521,
        ECCCurve::BrainpoolP256r1,
        ECCCurve::BrainpoolP384r1,
        ECCCurve::BrainpoolP512r1,
        ECCCurve::Secp256k1,
    ];
    for curve in curves {
        let oid = curve.oid();
        let mut head = vec![oid.len() as u8];
        head.extend(&oid);
        for len in LENGTHS.into_iter().chain([96, 97, 129]) {
            for prefix in [0x04, 0x40, 0x05] {
                let point = [head.clone(), value(len, prefix)].concat();
                note(run(19, &point));
                note(run(22, &point));
                note(run(18, &[point, vec![3, 1, 8, 7]].concat()));
            }
        }
    }
    // Native keys (X25519, X448, Ed25519, Ed448) cut short or too long.
    for algorithm in [25, 26, 27, 28] {
        for len in LENGTHS.into_iter().chain([56, 57, 58]) {
            note(run(algorithm, &vec![0x5b; len]));
        }
    }
    assert!(panics.is_empty(), "panicked: {panics:#?}");
}

#[test]
#[ignore = "a fuzz, for as long as ODD_FUZZ_SECONDS says"]
fn fuzz_odd_lengths() {
    let seconds = std::env::var("ODD_FUZZ_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut rng = ChaCha8Rng::seed_from_u64(0x0dd);
    let mut panics = std::collections::BTreeMap::<u8, (usize, String)>::new();
    let mut tried = 0u64;
    let curves = [
        ECCCurve::Curve25519Legacy,
        ECCCurve::Ed25519Legacy,
        ECCCurve::P256,
        ECCCurve::P384,
        ECCCurve::P521,
        ECCCurve::BrainpoolP256r1,
        ECCCurve::BrainpoolP384r1,
        ECCCurve::BrainpoolP512r1,
        ECCCurve::Secp256k1,
    ];
    while Instant::now() < end {
        tried += 1;
        let algorithm = [1u8, 16, 17, 18, 19, 20, 22, 25, 26, 27, 28][rng.random_range(0..11)];
        let random = |rng: &mut ChaCha8Rng| {
            let len = match rng.random_range(0..4) {
                0 => rng.random_range(0..4),
                1 => rng.random_range(0..70),
                2 => [64, 128, 129, 256, 384, 385, 512, 1024][rng.random_range(0..8)],
                _ => rng.random_range(0..600),
            };
            let mut v = vec![0u8; len];
            rng.fill_bytes(&mut v);
            if len > 0 && rng.random_bool(0.6) {
                v[len - 1] |= 1;
                v[0] |= 0x80;
            }
            v
        };
        let material = match algorithm {
            18 | 19 | 22 => {
                let oid = curves[rng.random_range(0..curves.len())].oid();
                let mut m = vec![oid.len() as u8];
                m.extend(&oid);
                let mut point = random(&mut rng);
                if let Some(first) = point.first_mut() {
                    *first = [0x04, 0x40, *first][rng.random_range(0..3)];
                }
                m.extend(mpi(&point));
                if algorithm == 18 {
                    m.extend([3, 1, 8, 7]);
                }
                m
            }
            25..=28 => random(&mut rng),
            17 if rng.random_bool(0.5) => {
                let p_octets = rng.random_range(21..=512);
                let pick = |rng: &mut ChaCha8Rng| match rng.random_range(0..3) {
                    0 => vec![2],
                    1 => vec![1 << rng.random_range(1..8)],
                    _ => random(rng),
                };
                let (g, y) = (pick(&mut rng), pick(&mut rng));
                dsa(p_octets, &g, &y)
            }
            _ => (0..rng.random_range(1..=4))
                .flat_map(|_| mpi(&random(&mut rng)))
                .collect(),
        };
        if let Err(what) = run(algorithm, &material) {
            panics.entry(algorithm).or_insert((0, what)).0 += 1;
        }
    }
    println!("{tried} keys tried, panics by algorithm: {panics:?}");
    assert!(panics.is_empty());
}
