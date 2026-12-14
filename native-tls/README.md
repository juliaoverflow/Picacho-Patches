# native-tls

Upstream: [`native-tls`](https://crates.io/crates/native-tls) 0.2.18, from
[rust-native-tls/rust-native-tls](https://github.com/rust-native-tls/rust-native-tls).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Steven Fackler and the rust-native-tls contributors.

`crate/` is the crates.io release with `patches/` applied in order. Its
backends build for their own systems; on another, `cargo check --target`
checks them (`x86_64-pc-windows-gnu` with [schannel](../schannel) patched as
well, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-apple-ios`).

## Patches

### 0001 Negotiated parameters

`TlsStream::negotiated_protocol` and `TlsStream::negotiated_cipher` say which
TLS version and cipher suite a connection's handshake settled on:

- OpenSSL (Linux, the BSDs, Android): `SSL_get_version`'s name for the
  version (so it builds against OpenSSL before 1.1.1 and LibreSSL too, which
  have no `SslVersion::TLS1_3`) and the current cipher's name (OpenSSL's own names, such as `ECDHE-RSA-AES128-GCM-SHA256`, and IANA's
  for TLS 1.3).
- Secure Transport (macOS, iOS): `SSLGetNegotiatedProtocolVersion` and
  `SSLGetNegotiatedCipher`, the suite named from IANA's registry (its number
  in hex where it isn't one of the suites listed). Its number is a `u32` on
  Intel Macs and a `u16` elsewhere; both are handled.
- SChannel (Windows): through [schannel](../schannel)'s patch 0001,
  `SECPKG_ATTR_CONNECTION_INFO` and `SECPKG_ATTR_CIPHER_INFO`.

The patch also moves `Cargo.lock`'s schannel from 0.1.28 to 0.1.30, the
release schannel's patch is made for, so the crate builds on its own for
Windows with schannel patched (`[patch.crates-io]` ignores a patch the lock
file doesn't select).

Upstream has no way to ask (it exposes the peer's certificate, the channel
binding and ALPN only), so Picacho's Settings → Developer → Sync Diagnostics
couldn't say how its connections to mail servers were secured: only a second
connection made with OpenSSL could, which on macOS and Windows isn't the TLS
library the accounts' connections use.

Remove this patch when Picacho moves to an upstream release that exposes the
negotiated protocol and cipher suite.

### 0002 Peer certificate chain

`TlsStream::peer_certificate_chain` gives the certificates the peer showed,
its own first:

- OpenSSL: the peer's certificate, then `SSL_get_peer_cert_chain`'s, without
  repeats.
- Secure Transport: the chain the trust evaluation built from what the peer
  sent (with the root it found, where it found one).
- SChannel: the peer's certificate, then the others in the store SChannel
  keeps with it.

Upstream exposes only the peer's own certificate. Picacho checks DANE TLSA
records (RFC 6698) on its IMAP, POP3, SMTP, ManageSieve and LDAP connections,
and records with usage 0 or 2 name an authority in the chain, not the
server's certificate.

Remove this patch when an upstream release exposes the peer's chain.

## Upgrading

```sh
scripts/vendor.sh rebuild native-tls <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
