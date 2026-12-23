# pgp

Upstream: [`pgp`](https://crates.io/crates/pgp) 0.23.0 (rPGP), from
[rpgp/rpgp](https://github.com/rpgp/rpgp).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the rPGP contributors.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
uses it for OpenPGP mail, directly and through `protected_email_bridge`
(Proton) and `openpgp-card-rpgp` (security keys).

## Patches

### 0001 RSA prime sizes

RSA secret keys whose primes don't fill whole 64-bit limbs (2080, 3073 or
4064 bits, say; 2048, 3072 and 4096 are fine) were written with leading zero
octets in the MPIs of `p` and `q`, which 0.22 didn't do
([rpgp#987](https://github.com/rpgp/rpgp/issues/987)). A key written that way
can't be parsed again; after a password change even the right password doesn't
open it. Existing keys of such sizes without a password didn't parse either
("Invalid checksum"), as reading writes the numbers again to check them.
Both `From<Odd<BoxedUint>>` conversions (`src/types/mpi.rs`) now strip the
zeros, as `Mpi` expects; the full-length copy is zeroized. The same
conversion writes the `p` of DSA keys.

`tests/rsa_uneven_primes.rs` reads keys of 2080, 3073 and 4064 bits written
by rPGP 0.22.1, with and without a password, and writes them back unchanged.

Remove when upstream has fixed rpgp#987.

### 0002 Curve25519 leading zeros

The same mistake, older than 0.23, in the secret of a `Curve25519Legacy` ECDH
key (`src/crypto/ecdh.rs`). A clamped scalar never has them, but other
software may store one unclamped, and then 1 in 256 has a leading zero octet,
left out of its MPI. Reading such a key padded the wrong end, which made
another key of it, and writing it kept the zero octets.

Remove when upstream reads and writes such keys.

The other secret numbers (RSA's `d` and `u`, DSA, ECDSA, the other ECDH
curves, Elgamal) are written without leading zeros upstream.

### 0003 Ed25519 leading zeros

GnuPG keeps the leading zero octets of a version 4 key's Ed25519 secret
(`EdDSALegacy`), which 1 key in 256 has, though an MPI has none. The checksum
of an unlocked secret covers them, but reading such a key compared it with one
over the secret as rPGP would write it: "Invalid checksum", in 0.22 too, and a
subkey like that kept the whole key from being read. Keys GnuPG locks weren't
affected, as their checksum is a SHA-1 of what was read; the old way of locking
with this checksum was. `PlainSecretParams::try_from_reader`
(`src/types/params/plain_secret.rs`) now sums the octets it read, whatever the
algorithm.

Such a key is written without the zeros, as before: GnuPG 2.4.9, rPGP 0.22.1
and unpatched 0.23.0 read it, locked and unlocked.

`tests/ed25519_leading_zeros.rs` has GnuPG's keys with one and two such octets
in the secret, a subkey's secret and the public point. A test beside the code
does the same with secrets of the other elliptic curve keys: those that are
MPIs (ECDH, ECDSA) now read with or without zeros, and the native ones
(Ed25519, X25519, Ed448, X448) have a fixed size and never had the mistake.
Of GnuPG's own keys only Ed25519's had it: 2,100 with Ed25519, X25519, NIST
P-256 and Brainpool curves were tried.

Remove when upstream reads such keys.

## Tests

```sh
cd crate
CARGO_TARGET_DIR=/tmp/pgp cargo test --release --locked \
    --features draft-wussler-openpgp-forwarding,pqc,malformed-artifact-compat
```

## Upgrading

```sh
scripts/vendor.sh rebuild pgp <version>
```

Then update the version above and the `pgp` version in Picacho's `Cargo.toml`
and Protected-Email-Bridge's, which have to select the same release.
