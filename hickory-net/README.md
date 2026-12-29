# hickory-net

Upstream: [`hickory-net`](https://crates.io/crates/hickory-net) 0.26.4, from
[hickory-dns/hickory-dns](https://github.com/hickory-dns/hickory-dns).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to the Hickory DNS developers and Google LLC.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
looks names up through it with DNS over HTTPS, TLS and QUIC, in its own
resolvers and in the one [mail-auth](../mail-auth) builds for DKIM, SPF and
DMARC, which it can't wrap.

## Patches

### 0001 Unit tests

The release leaves out upstream's `test-support` crate, so its unit tests
don't build. A stand-in for the one function they use, and `rcgen` for the
new tests' certificates. Nothing outside tests changes.

### 0002 Pad DoQ queries

Queries over QUIC are brought to a multiple of 128 octets with the EDNS(0)
Padding option (RFC 7830), which RFC 9250 §5.4 requires and RFC 8467 §4.1
sizes. A query that has the option already is left as it is, and so is one
with a TSIG signature, which covers the options.

### 0003 DoQ error codes

- A protocol error closes the connection with DOQ_PROTOCOL_ERROR (RFC 9250
  §4.3.3): a message ID other than 0, a response cut short or missing, more
  bytes after it (zone transfers excepted), or a STOP_SENDING before the query
  was written.
- A query that timed out or whose asker went away resets and stops its stream
  with DOQ_REQUEST_CANCELLED (§4.3.1). quinn's own way is code 0, and a FIN
  after a query written in part.
- `DoqErrorCode::UnspecifiedError` (0x5), which unknown codes too large for
  the enum read back as (§4.3.4).

A response that can't be parsed doesn't close the connection: its records are
a zone's, whose owner would get to end everyone else's queries.

### 0004 DoH authority

The URI of a DNS over HTTPS request (HTTP/2 and HTTP/3) has an IPv6 address
in brackets, and the port where it isn't 443. Upstream takes the server's
name as it is, which fails for an IPv6 address: the certificate check wants
it without brackets. `http::verify` compares the address without them.

### 0005 DoQ address changes

A connection isn't used again when it's over (idle, most often; RFC 9250
§4.4) or when this computer's address toward the server is another one
(§5.5.4). The query fails with `ConnectionClosed`, upon which
hickory-resolver connects again and sends it there.

- `TokioRuntimeProvider` binds QUIC's sockets to the address they'll send
  from rather than to any, so nothing of an old connection is sent from a new
  address. HTTP/3 uses the same sockets, without the check: after a change its
  query times out before the next one connects again.
- TLS sessions aren't resumed (§5.5.3: not from another address), unless the
  caller's configuration has 0-RTT on. quinn's address validation tokens were
  kept for one connection only already.

### 0006 DoQ servers

- A server that timed out, refused or failed the handshake isn't tried again
  for 30 seconds, doubled each time up to two minutes (RFC 9250 §5.2 suggests
  an hour, for which no name would be looked up where nothing else may be
  asked, long after an outage).
  It's remembered by its address, name and this computer's own address, and
  not at all if it answered within the last hour.
  `quic::forget_servers` has them all tried again.
- A connection that has idled for three quarters of its timeout isn't used
  again (§4.4). quinn doesn't tell the server's timeout, so it's taken for the
  30 seconds offered until a connection is found closed sooner.
- A response with `edns-tcp-keepalive` is a protocol error (§5.5.2).

### 0007 DoQ waits

The longest a silent server of 0006 is left alone is two minutes, not an hour:
after an outage of over an hour, a chosen service's lookups stayed off for up
to another hour.
`try_silent_servers_again` has them tried again at once, for a change of
network, and keeps what else is known of them.

Remove a patch when Picacho moves to an upstream release that does the same.

## Tests

```sh
cd crate
CARGO_TARGET_DIR=/tmp/hickory-net cargo test -q --lib \
    --features quic-ring,https-ring,h3-ring,dnssec-ring,mdns,webpki-roots
```

`quic::tests::test_quic_stream` needs a certificate from upstream's
repository and fails without it, and the `ipv6` tests need IPv6.

## Upgrading

```sh
scripts/vendor.sh rebuild hickory-net <version>
```

Then update the version above and the `hickory-resolver` version in Picacho's
`Cargo.toml`, which has to select the same release.
