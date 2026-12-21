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
before, and `cipher` from the connection (`negotiated_cipher_suite`, as rustls
names it: `TLS13_AES_256_GCM_SHA384`).

Picacho's Settings → Developer → Sync Diagnostics shows how its web connections
to mail servers (JMAP, Exchange Web Services, CalDAV, CardDAV) were secured,
as it does for IMAP, POP3, SMTP and ManageSieve; and Protected Email Bridge's
(rustls) connections to Proton, through its `tls-cipher` feature.

Remove this patch when Picacho moves to an upstream release whose native-tls
backend reports the version and cipher suite.

### 0002 Extended CONNECT

`RequestBuilder::extended_connect(protocol)` (async and blocking, with the
`http2` feature) makes a `CONNECT` an Extended CONNECT (RFC 8441 §4): its
`:protocol` pseudo-header goes to hyper as `hyper::ext::Protocol`, which
upstream's client never hands on from a request. `blocking::Response::upgrade`
gives the stream the response switched to (a `2xx` to an Extended CONNECT on
HTTP/2, or a `101` on HTTP/1.1) as a `blocking::Upgraded`: `Read` and `Write`,
with `set_read_timeout` and `set_write_timeout`, driven by the client's own
runtime as a blocking response's body is.

Picacho opens its JMAP WebSocket (RFC 8887) this way, as a stream of the
HTTP/2 connection its method calls, downloads and event stream already use,
so they share one connection with the same certificate checks and proxy.

Remove this patch when upstream reqwest passes `ext::Protocol` through and has
a blocking upgrade.

### 0003 Cloneable connector request

The request a connector layer gets (`Unnameable`, sealed) is `Clone`, so a
layer can call the connector it wraps more than once.

Picacho's layer needs a second transport connection where a server refuses
Encrypted ClientHello and gives new configurations (RFC 9849 section 6.1.6).
Upstream's request can only be used once, and repeating the whole HTTP request
instead isn't possible for bodies that are streamed.

Remove this patch when upstream's connector request is `Clone`.

## Upgrading

```sh
scripts/vendor.sh rebuild reqwest <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
