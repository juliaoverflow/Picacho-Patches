# LibrePGP patches: a guide for reviewers

Patches 0004 to 0008 teach rPGP to use keys only GnuPG makes.
This page says what each does, what it follows, where the specification and GnuPG differ, and what is least certain.

**No independent review of these patches has been completed yet.**
They were written by an AI agent, which also wrote the tests and this page.
The tests show that they agree with GnuPG; they don't show that they are safe.
Another agent reviewed how Picacho uses them, not the code here.

"The draft" is [draft-koch-librepgp-05](https://datatracker.ietf.org/doc/draft-koch-librepgp/05/) (March 2026).
GnuPG's functions are named as in 2.5.25's sources.

## Where to look first

If time is short, read these, in this order:

1. `key_encryption_key`, `ecdh_share` and `kmac256` in `src/crypto/librepgp_kyber.rs` (0007): the key derivation for Kyber.
2. `KyberPublicParams::encrypt` in the same file (0008): what makes new secrets.
3. `src/types/params/gnupg_sexp.rs` (0007): a parser and a decryption for GnuPG's own key format, on untrusted input.
4. `unlock_v5` in `src/types/params/librepgp.rs` (0004): a password-protected key's decryption, which GnuPG can't test for OCB.
5. The changes to code that ordinary keys use, listed below.

## What they never do

- Make a version 5 key, or a signature by one.
- Write GnuPG's OCB packet (tag 20) or version 6 PKESKs for these keys: mail to them is a version 3 PKESK before a SEIPD version 1 packet.
- Implement a primitive. ML-KEM, X25519, X448, Ed448, the Brainpool curves, AES key wrap, OCB, SHA-3 and cSHAKE are the RustCrypto and dalek crates rPGP has already, but for `cshake` 0.2, which is new.
  KMAC256 is assembled here from cSHAKE256 (`kmac256`).
  `x448` and `ed448-goldilocks` are pre-releases, the ones rPGP 0.23.0 uses.

## Changes to code other keys use

Most of the patches is in `librepgp.rs`, `librepgp_kyber.rs` and `gnupg_sexp.rs`, which only version 5 keys reach.
These places are shared, and a mistake there would affect version 4 and 6 keys:

| Where | Change | Why it should be harmless |
|---|---|---|
| `types/mpi.rs`, `bit_size` (0004) | A raw MPI that starts with a zero octet counts all its bits | `Mpi::from_slice` strips zeros, so only `from_raw` values can start with one. Before, their count was 8 bits short of the octets written |
| `composed/signed_key/key_parser.rs` (0004) | Version 5 subkeys accepted under version 4 primary keys, and the other way round | GnuPG makes both; version 6 rules are untouched |
| `packet/signature/types.rs` (0004) | A version 5 signature verifies only with a version 5 key, and other signatures never do | The check for version 6 stands beside it, unchanged |
| `packet/signature/config.rs` (0004, 0005) | The hashed area's length is 16 bits for all but version 6, which had 32 | Version 4 and 6 take the same branches as before |
| `packet/one_pass_signature.rs` (0005) | A version 3 one-pass packet matches a version 5 signature | Version 4 matches as before |
| `composed/message/reader/signed_many.rs`, `composed/cleartext.rs` (0005) | A signature is told the literal packet it covers (`for_literal`) | Does nothing for a signature that isn't version 5 |
| `crypto/ecdh.rs`, `encrypt` (0008) | The ephemeral point is written with `from_raw` | Every other curve's encoding starts with 0x04 or 0x40, never 0 |
| `PublicKeyAlgorithm::is_pqc` (0007) | Counts Kyber | `can_encrypt` doesn't, so programs that choose a subkey by it don't change |

## Patch by patch

### 0004 Version 5 keys

Reads and writes version 5 key packets, public and secret; computes their fingerprints and key IDs; verifies the signatures over keys (certifications, bindings, revocations).

| What | Draft | GnuPG |
|---|---|---|
| Public packet, with a count of its material | 5.5.2 | `parse_key` (`g10/parse-packet.c`), `do_key` (`g10/build-packet.c`) |
| Secret packet, its two counts, protection by CFB and OCB | 5.5.3 | the same |
| X25519, X448 and Ed448 under short OIDs | 5.6.5, 5.6.6, 9.2 | the same |
| Fingerprint and key ID (its first octets) | 12.2 | `do_hash_public_key`, `v5_fingerprint_from_pk` (`g10/keyid.c`) |
| Signatures over keys | 5.2.4 | `hash_sigversion_to_magic` (`g10/sign.c`), `check_signature_end_simple` (`g10/sig-check.c`) |

- **Leading zeros.** The draft's "SOS" is an MPI that keeps them. A version 5 key packet is refused unless it is written back octet for octet, as the fingerprint is computed from the parsed form. So a key with some other, equivalent encoding would be refused.
- **What's refused.** Any algorithm the draft doesn't list for version 5; OCB with anything but the draft's 15-octet nonce and a zero octet; S2K usages other than 0, 253, 254, and 255 for one form of GnuPG's (see 0007).

Least sure: OCB protection (usage 253). GnuPG has never written it for a version 5 key we found, so it is tested only with a key locked by `librepgp-ocb-lock.py`, written from the same reading of the draft.
A misreading would be in both.

### 0005 Version 5 signatures over documents

| What | Draft | GnuPG |
|---|---|---|
| The literal packet's format, name and date are hashed too | 5.2.4 | `hash_sigversion_to_magic`, `check_signature_end_simple`, `proc_plaintext` (`g10/mainproc.c`) |
| "Literal Data Meta Hash" (subpacket 40) makes one invalid | 5.2.3.33 | has its number, but doesn't use it |

- Detached signatures hash six zero octets, cleartext ones "t" and five zeros.
- `SignatureVersionSpecific::V5` keeps those octets, set by the reader that found the signature. A program that takes a signature out of a message and verifies it as a detached one gets a failure, not a false success.
- Where compression or encryption lies between the signature and the literal packet, no literal packet is found and the signature doesn't verify. GnuPG doesn't write such messages.

Least sure: whether another reader of messages in the crate should call `for_literal` and doesn't. It would fail closed.

### 0006 Decryption to version 5 ECDH subkeys

| What | Draft | GnuPG |
|---|---|---|
| X448 for algorithm 18 | 5.6.6, 13.5 | `ecc_kem_decrypt` (`agent/pkdecrypt.c`) |
| The first 20 octets of the fingerprint in the KDF | 13.5 | `ecc_build_kdf_params` (`g10/ecdh.c`) |

This is not RFC 9580's X448, which has another derivation.
Points of low order are refused by `x448::PublicKey::from_bytes`.
Brainpool P-512 isn't supported, as in version 4 keys.

### 0007 Kyber: keys and decryption

Algorithm 8: ML-KEM-768 or -1024 together with ECDH, in version 5 subkeys. Not RFC 9980's ML-KEM, which differs in framing, key derivation and curves.

| What | Draft | GnuPG |
|---|---|---|
| Key material | 5.6.7 | `parse_key` |
| PKESK | 5.1 | `parse_pubkeyenc` (`g10/parse-packet.c`) |
| ECDH's share: SHA3-256 or SHA3-512 of the shared secret, the ephemeral point and the public point | 14.1.1, 14.1.2 | `gnupg_ecc_kem_simple_kdf`, `ecc_table` (`common/kem.c`) |
| Combining both shares with KMAC256 | 14.1.4 | `gnupg_kem_combiner` (`common/kem.c`) |
| Decryption as a whole | 14.1.6 | `composite_pgp_kem_decrypt` (`agent/pkdecrypt.c`), `get_it` (`g10/pubkey-enc.c`) |
| Secret keys as S-expressions, locked | not in the draft | `secret_key_to_mode1003` (`g10/export.c`), `agent_unprotect`, `do_decryption` (`agent/protect.c`) |

Where the draft and GnuPG differ, and what is done here:

1. **Brainpool curves hash the whole point.** The draft's 14.1.2 hashes the x coordinate of the shared point (`S_x`). GnuPG hashes the whole uncompressed point, 65 or 97 octets (`point_len` in `ecc_table`). This follows GnuPG: with the draft's form, nothing GnuPG makes could be read. If GnuPG changes to match its draft, these two curves break; X25519 and X448 aren't affected.
2. **Secret keys.** The draft's 5.6.7 has them as a plain packet. GnuPG exports only its agent's S-expressions, under S2K usage 255 (which the draft forbids in version 5 keys) and its S2K extension 3. It also can't read the draft's form: `read_raw_octet_string` (`g10/parse-packet.c`) checks the wrong variable before choosing its limit, which leaves 2,048 octets where an ML-KEM-768 secret has 2,400. Both forms are read here; GnuPG's is written.
3. **Curve25519's OID.** The draft's 5.6.7 says 1.3.102.110, but its 9.2 and GnuPG have 1.3.101.110, as here. GnuPG also takes the old OID (1.3.6.1.4.1.3029.1.5.1) with a warning about keys made during development. Here such a key is kept but can't be used.

Choices made here:

- A secret key is refused unless its ECDH scalar gives the public point, and the ML-KEM secret contains the public key.
- A session key is refused unless it is as long as its cipher's key, and the cipher is AES.
- The four combinations GnuPG's menu offers can be used (`ask_kyber_variant` in `g10/keygen.c`). Its `common/kem.c` has more curves: Brainpool P-512, which RustCrypto lacks, and NIST's. Keys over those are read and kept, but not used.
- A PKESK that can't be parsed becomes one of an unknown algorithm, so that other recipients' still work.

Least sure:

- `gnupg_sexp.rs`: what is authenticated (the key without its `protected` list, brackets included), and the S2K count, which GnuPG stores as a plain number but as a coded octet below 256. Both were taken from GnuPG's code and hold for its keys. A locked key may ask for up to 2 GiB of SHA-1, a few seconds, which is accepted.
- `kmac256`: checked with NIST's KMAC256 samples 4 to 6, whose keys and outputs have other lengths than here.
- Whether every secret is wiped. `Zeroizing` is used throughout, but what the crates copy inside wasn't followed.
- Timing. No code here compares secrets, but nothing was measured. ML-KEM rejects implicitly, so a damaged ciphertext is found by the key unwrapping.

### 0008 Encryption to version 5 keys

| What | Draft | GnuPG |
|---|---|---|
| ECDH | 13.5 | `do_encrypt_ecdh` (`g10/pkglue.c`) |
| KDF and KEK have to be the curve's | 13.5.1 | `pk_ecdh_default_params` (`g10/ecdh.c`) |
| Kyber | 14.1.5 | `do_encrypt_kem` (`g10/pkglue.c`) |

- **384-bit curves.** The draft demands AES-192 as the KEK. GnuPG makes keys with AES-256 (`kek_params_table`). Both are taken.
- **OCB packets.** The draft prefers them, and allows SEIPD version 1. Only the latter is written, so that one message can go to other people's keys too.

Least sure: that the ephemeral scalars are drawn correctly. For X25519 and X448 they are random octets, clamped by the crates; for Brainpool they come from `SecretKey::generate_from_rng`.

## What the tests show

`crate/tests/librepgp.rs`, with keys and messages GnuPG 2.4.9 and 2.5.25 made:

- Ten keys are read, have GnuPG's fingerprints, verify and are written back octet for octet (unlocked Kyber keys in a form that reads the same).
- Signatures of four keys verify, five kinds each. They don't after a change to the text, the signature, or the literal packet's name or date, or with another key.
- Messages to every supported curve open, alone and with several recipients, and so do those the crate makes itself.
- Keys, signatures and session keys were damaged one octet at a time, in each place, and cut short: nothing passes that shouldn't, and nothing panics. For the locked Kyber key only every 499th place is tried, as each attempt is slow.

`librepgp-interop/run.sh` has GnuPG and the crate open each other's messages (below). With 2.5.25, 1,200 of 1,200 opened each way; with 2.4.9, which has no Kyber, 70 of 70.
Once, by hand: the crate read the keys and opened messages for samples 1 to 4 of GnuPG's own Kyber tests (`tests/openpgp/samplekeys/pqc-sample-*`). Sample 5 has Brainpool P-512.

## What they don't show

- That any of this is secure: see the top of this page.
- That the draft's own form of a Kyber secret key, or OCB protection, is as someone else would write it.
- Anything about another implementation than GnuPG. Every vector is from GnuPG or made here.
- Damage was one octet at a time, with a few patterns. There was no fuzzing.
- Timing, memory left behind, and 32-bit targets.

## Making the vectors again

Needs GnuPG 2.4 (Vera's and Zoe's keys) and 2.5.25 or newer (everything else), which don't have to be installed.
No keyring of yours is touched: each script has a temporary one.

```sh
mkdir /tmp/vectors
./librepgp-vectors.sh /usr/bin/gpg ~/gnupg-2.5.25/bin/gpg /tmp/vectors
./librepgp-ocb-lock.py /tmp/vectors/vera.sec.asc /tmp/vectors/vera-ocb.sec.asc
./librepgp-interop/run.sh ~/gnupg-2.5.25/bin/gpg /tmp/vectors 50
```

Keys are random, so new ones have other fingerprints.
To run the crate's tests on them, copy them over those in `crate/tests/librepgp` and put the fingerprints the first script prints in the two `FINGERPRINTS` tables of `crate/tests/librepgp.rs`.
That was done once with everything remade, and all 20 tests passed.

`zeros-ed25519.sec.asc` and `zeros-ed448.sec.asc` were picked from many version 5 keys GnuPG made: the first has a subkey whose secret starts with a zero octet, the second a signature with a value that does.
They don't depend on the others and can stay.

The password of the locked keys is `1234`: Walt, Zoe, Kim, Pia, and Vera's OCB copy.
