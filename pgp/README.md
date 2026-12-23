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
