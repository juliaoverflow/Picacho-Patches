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

### 0003 Encrypted ClientHello and the tls-exporter binding

Encrypted ClientHello (ECH, RFC 9849), with OpenSSL 4.0 or later:

- `TlsConnectorBuilder::encrypted_hello` takes a function a connector asks, for
  each connection and with the name connected to, what its ClientHello says:
  nothing, a dummy extension (GREASE), or an offer with an `ECHConfigList`.
  A connector serves many servers, and callers such as reqwest hand it only a
  name and a stream, so the configurations can't be given with the connection.
- Configurations are checked one by one (RFC 9849 sections 4.2 and 6.1.7) and
  the first usable one is offered: OpenSSL refuses a whole list for one it
  can't use. With none, the connection is only greased.
- An offer takes TLS 1.3 only: the inner ClientHello may not offer TLS 1.2
  (section 6.1), and OpenSSL gives both the same versions. A server with
  nothing newer than TLS 1.2 therefore fails the handshake.
- `Error::ech_rejection` gives the server's `retry_configs`, or that it sent
  none, only where the server finished the handshake with a certificate that
  verified for the configuration's public name (in its DNS names, never its
  common name). A connector that accepts invalid certificates never gives
  one. OpenSSL ends a rejected handshake before a client certificate is sent.
- `retry_configs` in which OpenSSL can't use some configuration can't be read
  at all (`SSL_ech_get1_retry_config` fails); that is a plain failure.
- `TlsStream::ech_accepted`, `ech_supported`, `ech_usable` and
  `ech_well_formed` say the rest.

Neither the openssl nor the openssl-sys crate binds these functions, so
`src/imp/ech.rs` declares them, and takes `foreign-types` (already openssl's) for the
`SSL` pointer. `build.rs` compiles it only against OpenSSL 4.0 or later built
with ECH. With an older OpenSSL, LibreSSL, SChannel or Secure Transport,
`ech_supported` is false and connections are made as before.

`TlsStream::tls_exporter` gives RFC 9266's channel binding, on TLS 1.3 only:
for TLS 1.2 it isn't defined where renegotiation is enabled (section 4.2),
which this crate leaves on. `None` on Windows (the schannel crate doesn't wrap
its exporter) and Apple platforms (Secure Transport has none).

The patch moves `Cargo.lock`'s openssl, openssl-sys and openssl-src to
releases that know OpenSSL 4. `src/ech_test.rs` needs OpenSSL 4's `openssl`
command. With OpenSSL 4.1, ten of the crate's own tests fail with or without this
patch, on a connection closed without `close_notify`, and `alpn_google_invalid`
fails on Google's answer.

Picacho hides its web servers' names with it and binds SCRAM sign-ins to TLS
1.3 connections.

Remove the ECH part when an upstream release offers ECH with retry
configurations, and `tls_exporter` when one exposes the exporter or RFC 9266's
binding.

## Upgrading

```sh
scripts/vendor.sh rebuild native-tls <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
