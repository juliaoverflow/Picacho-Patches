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

### 0004 HTTP/3 connections

With the `http3` feature, other clients stay as they were:

- it builds without `--cfg reqwest_unstable`;
- native-tls stays the default TLS backend where both are enabled (upstream
  switches every client that doesn't choose to rustls), and still offers
  HTTP/2 (upstream drops native-tls's ALPN).

`ClientBuilder::http3_tls` (async and blocking) takes a `tls::Http3Tls`, asked
for a rustls configuration before each HTTP/3 connection, by host and port,
whichever backend the client uses over TCP. It can refuse the connection
before anything is looked up or sent, and hears how the handshake went before
any request is sent. Upstream has one fixed configuration, and connector
layers never see HTTP/3 connections.

Also:

- a request a proxy would take is refused over HTTP/3 (or, from patch 0006,
  goes through it), which upstream sends around the proxy;
- the client's connect timeout applies;
- responses carry `TlsInfo` (without the cipher suite, which quinn doesn't
  tell);
- the UDP socket opens with the first HTTP/3 connection (upstream opens one
  for every client rustls backs), over IPv4 alone where there is no IPv6;
- a request is sent again only where the server says it left it alone
  (`GOAWAY` before it was sent, `H3_REQUEST_REJECTED`), and a connection that
  is over or closing leaves the pool.

A request goes over HTTP/3 only with `Version::HTTP_3`, as upstream, until
patch 0005.

Picacho checks certificates itself (authorities, exceptions, DANE), which it
can't do for HTTP/3 upstream.

Remove this patch when upstream has a TLS hook for each HTTP/3 connection,
refuses proxied requests, and leaves native-tls clients alone.

### 0005 HTTP/3 where it's chosen

`ClientBuilder::http3_choice` (async and blocking) takes an `Http3Choice`,
which says for each https request whether it may go over HTTP/3 and how long it
waits for a connection. It hears each TCP answer's headers (for `Alt-Svc`) and
how HTTP/3 connections went. It is asked under redirects and retries, so for
each hop. Requests with a version of their own, `CONNECT`s and those a proxy
takes (but see patch 0006) stay on TCP.

- Without a connection in time, a request goes over TCP, while connecting goes
  on for later ones.
- A request falls back to TCP only where its `HEADERS` frame wasn't all
  written, so no server acts on it twice. Its body, streamed ones too, is then
  untouched.
- Connections are kept alive (answers may take longer than an idle timeout),
  closed after half a minute without requests, given up after 20 seconds of
  silence, and not used again once the system slept.

It also mends 0004 (and upstream, where a pooled connection expires): h3
closes a connection with its last `SendRequest`, cutting off answers still
coming, so those hold one.

Remove this patch when upstream finds and falls back from HTTP/3 itself.

### 0006 HTTP/3 through SOCKS5

A request a `socks5` or `socks5h` proxy takes can go over HTTP/3 through the
proxy's UDP relay (RFC 1928 section 7), with the proxy's credentials, names
looked up where they are over TCP, and an association for each connection. The
relay ending ends the connection. Nothing goes around the proxy: where it has
no relay, or drops what it is given, the request falls back to TCP through it.
Other proxies' requests stay on TCP.

Connections are pooled by proxy too, so another proxy or none gets one of its
own. `Http3Choice` is told which proxy is on the way (`Http3Server::proxy`,
without credentials), and `Http3Choice::on` turns all of it off at once.

Datagrams aren't grown past 1200 bytes there (no path MTU discovery), which
leaves room for the relay's header.

Remove this patch when upstream sends HTTP/3 through SOCKS5 proxies.

### 0007 h3 0.0.9

h3 0.0.9 and h3-quinn 0.0.12, for upstream's 0.0.8 and 0.0.10. h3-quinn sends
what is still buffered before it ends a stream, without which a request's body
could arrive cut off; h3 bounds the work and memory a server's frames can cost.

Remove this patch when upstream takes these or later.

## Tests

`http3-tests/` tests patches 0004 to 0007 against HTTP/3 servers and SOCKS5
proxies on this computer (a few minutes, mostly waiting on timeouts; needs
OpenSSL to build against):

```sh
cd reqwest/http3-tests && cargo test -- --test-threads=1
```

### 0008 A reset SOCKS5 control connection

`src/async_impl/h3_client/socks.rs`. A reset of the proxy's control connection
was handed to quinn as `ConnectionReset`, which its endpoint skips to poll the
socket again; where a system reports the reset each time, that spins until the
connection idles out. It's `UnexpectedEof` now, as when the proxy closes it.
`cargo test -q --lib --features http3 socks` in `crate/` (with
`RUSTFLAGS="--cfg reqwest_unstable"`) tests it. Needs 0006.

Remove with 0006.

## Upgrading

```sh
scripts/vendor.sh rebuild reqwest <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
