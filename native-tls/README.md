# native-tls

Upstream: [`native-tls`](https://crates.io/crates/native-tls) 0.2.18, from
[rust-native-tls/rust-native-tls](https://github.com/rust-native-tls/rust-native-tls).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Steven Fackler and the rust-native-tls contributors.

`crate/` is the crates.io release with `patches/` applied in order. Its
backends build for their own systems; on another, `cargo check --target`
checks them (`x86_64-pc-windows-gnu` with [schannel](../schannel) patched as
well, `aarch64-apple-darwin`, `aarch64-apple-ios`).

## Patches

### 0001 Negotiated parameters

`TlsStream::negotiated_protocol` and `TlsStream::negotiated_cipher` say which
TLS version and cipher suite a connection's handshake settled on:

- OpenSSL (Linux, the BSDs, Android): `SSL_version` and the current cipher's
  name (OpenSSL's own names, such as `ECDHE-RSA-AES128-GCM-SHA256`, and IANA's
  for TLS 1.3).
- Secure Transport (macOS, iOS): `SSLGetNegotiatedProtocolVersion` and
  `SSLGetNegotiatedCipher`, the suite named from IANA's registry (its number
  in hex where it isn't one of the suites listed).
- SChannel (Windows): through [schannel](../schannel)'s patch 0001,
  `SECPKG_ATTR_CONNECTION_INFO` and `SECPKG_ATTR_CIPHER_INFO`.

Upstream has no way to ask (it exposes the peer's certificate, the channel
binding and ALPN only), so Picacho's Settings → Diagnostics couldn't say how
its connections to mail servers were secured: only a second connection made
with OpenSSL could, which on macOS and Windows isn't the TLS library the
accounts' connections use.

Remove this patch when Picacho moves to an upstream release that exposes the
negotiated protocol and cipher suite.

## Upgrading

```sh
scripts/vendor.sh rebuild native-tls <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
