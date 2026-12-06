# webauthn-authenticator-rs

Upstream: [`webauthn-authenticator-rs`](https://crates.io/crates/webauthn-authenticator-rs)
0.6.2, from [kanidm/webauthn-rs](https://github.com/kanidm/webauthn-rs).
License: MPL-2.0 (`LICENSE`). Copyright belongs to William Brown, Michael
Farrell and the webauthn-rs contributors.

`crate/` is the crates.io release with `patches/` applied in order. To run
the crate's tests, copy `crate/` elsewhere, delete `Cargo.lock` there and run
`cargo test --lib --features ctap2,usb,cable`. Picacho builds it with its
own lock file.

## Patches

### 0001 hmac-secret

The `hmac-secret` extension (CTAP 2.1 §12.5), which Picacho uses to unlock
its app lock and to unwrap its encrypted database's key with a security key
(`src/sync/fido_secret.rs`, `src/manage/vault_keys.rs`). Upstream sends no
request extensions and reads none back.

`src/ctap2/hmac_secret.rs` adds, on every CTAP2 authenticator
(`Ctap20Authenticator`, so also through `CtapAuthenticator`'s `Deref`):

- `supports_hmac_secret()`: `authenticatorGetInfo` lists the extension;
- `verifies_user()`: it has a PIN set, built-in verification, or `alwaysUv`;
- `make_hmac_secret_credential(client_data_hash, rp, user, verify)`: a
  non-discoverable ES256 (or EdDSA) credential with `hmac-secret` on, its ID
  read from the attested credential data; an authenticator that made it
  without the extension is `NotSupported`;
- `get_hmac_secret(client_data_hash, rp_id, credentials, salt1, salt2,
  verify)`: a `getAssertion` with the extension's input (the platform's
  key-agreement key, the salts encrypted with the shared secret and their
  MAC, and the PIN/UV protocol unless it is one), whose output is decrypted
  into `HmacSecretOutput` (zeroized on drop), with the credential that
  answered (an answer naming one that wasn't asked for is
  `InvalidAssertion`) and whether the user was verified (the `UV` flag, which on CTAP
  2.1 authenticators chooses the secret used).

With `verify`, the user is verified through the same PIN/UV token logic as
`perform_auth` (with `UserVerificationPolicy::Required`); without, the
command asks only for presence. `authenticatorData` is parsed strictly:
lengths are checked, credential IDs are at most 1023 bytes, and bytes no
flag accounts for are an error. `PinUvPlatformInterface` gains a
`public_key()` accessor for the extension's `keyAgreement`.

The tests drive both PIN/UV protocols against an emulated authenticator
that computes the outputs as CTAP specifies.

Remove this patch when Picacho moves to a release that supports
`hmac-secret` (or PRF) on CTAP2 authenticators.
