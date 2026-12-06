# reqwest

Upstream: [`reqwest`](https://crates.io/crates/reqwest) 0.13.5, from
[seanmonstar/reqwest](https://github.com/seanmonstar/reqwest).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Sean McArthur and the reqwest contributors.

`crate/` is the crates.io release with `patches/` applied in order. It needs
[native-tls](../native-tls) patched as well (its patch 0001).

## Patches

### 0001 Negotiated parameters

A response's `TlsInfo` (with `ClientBuilder::tls_info`) says the TLS version
(`version`) and cipher suite (`cipher`, new) its native-tls connection settled
on, read through native-tls's patch 0001 (`TlsInfo::from_native_tls`, used by
every native-tls connector). Upstream's `version` was always `None` with
native-tls, which has no way to ask; rustls connections report `version` as
before, and `cipher` as `None`.

Picacho's Settings → Diagnostics shows how its web connections to mail servers
(JMAP, Exchange Web Services, CalDAV, CardDAV) were secured, as it does for
IMAP, POP3, SMTP and ManageSieve.

Remove this patch when Picacho moves to an upstream release whose native-tls
backend reports the version and cipher suite.

## Upgrading

```sh
scripts/vendor.sh rebuild reqwest <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
