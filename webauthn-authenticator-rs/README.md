# webauthn-authenticator-rs

Upstream: [`webauthn-authenticator-rs`](https://crates.io/crates/webauthn-authenticator-rs)
0.6.3, from [kanidm/webauthn-rs](https://github.com/kanidm/webauthn-rs).
License: MPL-2.0 (`LICENSE`). Copyright belongs to William Brown, Michael
Farrell and the webauthn-rs contributors.

`crate/` is the crates.io release with `patches/` applied in order. To run
the crate's tests, copy `crate/` elsewhere, delete `Cargo.lock` there and run
`cargo test --lib --features ctap2,usb,cable`. Picacho builds it with its
own lock file.

## Patches

### 0001 hmac-secret

The `hmac-secret` extension (CTAP 2.1 §12.5), directly and through
Windows' WebAuthn API, which Picacho uses to unlock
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

On Windows, `src/win10/hmac_secret.rs` does the same through Windows'
WebAuthn API (webauthn.dll), which holds security keys for programs without
administrator rights: `supports_hmac_secret()` (API version 3, Windows 10
21H2 and Windows 11), `make_hmac_secret_credential` (a cross-platform,
non-discoverable credential with the `hmac-secret` extension, its `UV` flag
read back) and `get_hmac_secret` (salts as WebAuthn PRF inputs, which
Windows hashes into `hmac-secret` salts; outputs in `WinHmacSecretOutput`,
zeroized on drop). windows 0.41 predates the fields involved, so assertion
options version 6 (`pHmacSecretSaltValues`) and assertion version 3
(`pHmacSecret`) are declared there from `webauthn.h`, each starting with the
binding's structure; a test checks the extra fields sit where the flat C
structures put them. Operations get a cancellation id, and are cancelled
(`WebAuthNCancelCurrentOperation`) from another thread once the caller's flag
is set. `Win10::cancellable(flag)` gives `perform_auth` and
`perform_register` the same, and webauthn.dll's errors map to the library's
(a cancel is `Cancelled`, an unknown credential `Ctap2NoCredentials`, a
timeout `Ctap2UserActionTimeout`) rather than all being `Internal`.

The Windows tests run under Wine: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine
cargo test --lib --features win10,ctap2,usb --target x86_64-pc-windows-gnu`.

Remove this patch when Picacho moves to a release that supports
`hmac-secret` (or PRF) on CTAP2 authenticators and through webauthn.dll.
