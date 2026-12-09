# schannel

Upstream: [`schannel`](https://crates.io/crates/schannel) 0.1.31, from
[steffengy/schannel-rs](https://github.com/steffengy/schannel-rs).
License: MIT (`LICENSE.md`). Copyright belongs to steffengy and the
schannel-rs contributors.

`crate/` is the crates.io release with `patches/` applied in order. The crate
builds only for Windows; on another system, `cargo check --target
x86_64-pc-windows-gnu` checks it.

## Patches

### 0001 Negotiated parameters

`TlsStream::negotiated_protocol` and `TlsStream::negotiated_cipher_suite` ask
SChannel which protocol version (`SECPKG_ATTR_CONNECTION_INFO`'s
`dwProtocol`, as a `Protocol`) and cipher suite (`SECPKG_ATTR_CIPHER_INFO`'s
`szCipherSuite`, IANA's name) a connection's handshake settled on. The
cipher information's structure has its version (`SECPKGCONTEXT_CIPHERINFO_V1`)
set before it is asked for, as SChannel requires. Since 0.1.31 the crate
declares the Windows API it uses itself (`src/bindings.rs`, rather than
windows-sys); the attributes, their structures and the version are added
there. For [native-tls](../native-tls)'s patch 0001.

Remove this patch when Picacho moves to an upstream release that exposes the
negotiated protocol and cipher suite (or native-tls stops needing them from
here).

### 0002 Warnings

No compiler warnings, which Cargo shows for this path dependency in every
Windows build of Picacho: the elided lifetimes of returned borrows written
as `'_`, and `CertChain`'s context, never read but kept so the chain it
points into stays alive, marked as such. (Upstream replaced the deprecated
`u32::max_value()` itself in 0.1.31.)

Remove this patch with an upstream release that has none of these warnings.

## Upgrading

```sh
scripts/vendor.sh rebuild schannel <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
