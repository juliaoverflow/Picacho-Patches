# pgp

Upstream: [`pgp`](https://crates.io/crates/pgp) 0.23.1 (rPGP), from
[rpgp/rpgp](https://github.com/rpgp/rpgp).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the rPGP contributors.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
uses it for OpenPGP mail, directly and through `protected_email_bridge`
(Proton) and `openpgp-card-rpgp` (security keys).

## Patches

### 0002 Curve25519 leading zeros

The secret of a `Curve25519Legacy` ECDH key was written with leading zero
octets in its MPI (`src/crypto/ecdh.rs`). A clamped scalar never has them, but
other software may store one unclamped, and then 1 in 256 has a leading zero
octet, left out of its MPI. Reading such a key padded the wrong end, which made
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

### 0004 LibrePGP: version 5 keys

GnuPG makes keys of its own OpenPGP branch, LibrePGP
([draft-koch-librepgp](https://datatracker.ietf.org/doc/draft-koch-librepgp/),
which rPGP declines to support): always for X448, Ed448 and Kyber, and for
other algorithms when asked to. These patches read and use them; they make
none, and sign nothing with them. What only LibrePGP has is in files of its
own. [LIBREPGP.md](LIBREPGP.md) is a guide for reviewing them: no independent
review has been completed yet.

This one reads and writes version 5 key packets, public and secret
(`src/types/params/librepgp.rs`: the counts around the secret key, OCB
protection, X25519, X448 and Ed448 under their short OIDs, octet strings that
keep their leading zeros), computes their SHA-256 fingerprints, and verifies
the version 5 signatures over them. A version 5 key may have version 4
subkeys and the other way round, as GnuPG has it. A version 5 key verifies no
signature but version 5's, and no other key does.

`tests/librepgp.rs` reads keys GnuPG 2.4.9 and 2.5.25 made (its header tells
how), compares fingerprints, writes them back octet for octet, and damages
every octet of them.

### 0005 LibrePGP: version 5 signatures over documents

A version 5 signature covers the Literal Data packet's format, name and date
besides its data; six zero octets where there is none (detached), and "t"
with five for cleartext. `SignatureVersionSpecific::V5` holds what applies,
set where the signature is read, so `verify` needs nothing more.

`tests/librepgp.rs` checks what GnuPG signed (detached, cleartext, in a
message, beside a version 4 signature), and the same changed, cut, taken from
one place to another, or checked with another key.

### 0006 LibrePGP: decryption with version 5 keys

ECDH with X448 (algorithm 18, not RFC 9580's X448), and the first 20 octets
of a version 5 fingerprint in ECDH's key derivation. `tests/librepgp.rs`
decrypts what GnuPG encrypted to X25519 under both OIDs, X448, NIST P-521,
Brainpool P-384 and RSA subkeys, and damages it.
Brainpool P-512 isn't supported, as in version 4 keys.

### 0007 LibrePGP: Kyber

Public-key algorithm 8, ML-KEM-768 or -1024 with ECDH over X25519, X448 or
Brainpool P-256 and P-384, in version 5 subkeys of version 4 and 5 keys, with
the `pqc` feature (`src/crypto/librepgp_kyber.rs`). Kyber keys over another
curve (Brainpool P-512, which RustCrypto lacks, and NIST's) are read and kept,
but can't be used (`KyberPublicParams::is_supported`).
KMAC256 is SP 800-185's framing around RustCrypto's `cshake`, the one new
dependency, checked with NIST's samples.

Where the draft and GnuPG 2.5.25 differ, this follows GnuPG: over Brainpool
curves the key share is a hash of the whole point, not of its x coordinate.
And GnuPG exports Kyber secret keys only as the S-expressions its agent keeps,
locked or not, and can't read them in the draft's form (its limit for such a
field is lower than ML-KEM's secret keys are long), so
`src/types/params/gnupg_sexp.rs` reads and writes those. The draft's form is
read too.

`PublicKeyAlgorithm::can_encrypt` doesn't count Kyber, so programs that choose
a subkey by it don't begin to encrypt in LibrePGP's format.

### 0008 LibrePGP: encryption to version 5 keys

ECDH to version 5 subkeys (whose KDF and KEK have to be their curve's, or
AES-256 for the 384-bit curves, as GnuPG has it) and Kyber, both in version 3
PKESKs before the usual SEIPD version 1, which GnuPG reads. Never in version 6
PKESKs. There is no encryption in GnuPG's OCB packet.

GnuPG 2.5.25 decrypted 1,200 messages made this way, and 2.4.9 those without
Kyber (`librepgp-interop/run.sh`).

### 0009 DSA keys with a short `g` or `y`

An MPI is read as a number as wide as its own octets. `g` and `y` of a DSA key
are usually as long as `p`, but nothing says they are, and the arithmetic of
checking and verifying asserts it: a key with a shorter one panicked
(crypto-bigint, in release builds too) wherever it was parsed, so a mail could
carry it in an Autocrypt header. `DsaPublicParams::try_from_mpi`
(`src/types/params/public/dsa.rs`) now brings both to the width of `p`, and
refuses a `p` less than twice as long as `q`, with which verifying a signature
overflows (no real key comes near: `p` has 1,024 bits and more, `q` 256 at
most).

`tests/odd_lengths.rs` makes key packets of every algorithm by hand, with
parameters of lengths no program writes, reads each and verifies and encrypts
with it; its ignored test goes on with random ones
(`ODD_FUZZ_SECONDS`).

Remove when upstream reads such keys without panicking.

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
