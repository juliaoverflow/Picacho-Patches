# imap

Upstream: [`imap`](https://crates.io/crates/imap) 2.4.1, from
[jonhoo/rust-imap](https://github.com/jonhoo/rust-imap).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Matt McCoy, Jon Gjengset and the rust-imap contributors.

`crate/` is the crates.io release with `patches/` applied in order. Its
`Cargo.lock` is the release's own and pins dependencies too old to build
today; to run the crate's tests, copy `crate/` elsewhere, delete
`Cargo.lock` there and run `cargo test --lib`. Picacho builds it with its
own lock file.

## Patches

### 0001 Whole responses

`read_response_onto` in `src/client.rs` reads each response whole before
parsing it: a literal (`{n}`, `{n+}` or literal8's `~{n}` ending a line of
untagged data, RFC 9051 §4.3) is read as its n bytes, then the line after
it, and the response is parsed once. Upstream parsed the response again from
its start after every line it read, so a response with many literals took
time quadratic in its size: 0.75 MB of one-byte literals took two minutes,
and the 32 MB Picacho allows would take days. A tagged reply's, a
continuation's and an untagged status's text is never taken for a
literal; where the parser finds one the framing didn't (a literal in a
status response's code), what it announces is read as the parser asks, a
bounded number of times.

Also: a tagged reply to another command is an error rather than a panic;
a literal size too large to hold is an error rather than a wait; literal
bytes are read as they arrive, not into memory set aside for the announced
size; and the debug output no longer panics on a line shorter than CRLF.

The crate doesn't bound a response's size itself: a literal or a line is
read for as long as it goes on. Picacho bounds every command's responses
underneath it, at the socket (`RESPONSE_LIMIT`, 32 MB, in its
`src/sync/wire.rs`), so a server can't make it allocate more; another user
of this patch needs a bound of its own there.

Remove this patch when Picacho moves to an `imap` release that reads
responses this way.

### 0002 Resync after unreadable

`read_response_onto` sets aside an untagged response that was framed whole
but doesn't parse. For example, Outlook's BODYSTRUCTURE for some messages
has raw 8-bit names or empty parameter lists. It then reads the rest of the
reply up to the tagged one, and returns `Error::Parse(ParseError::Invalid)`
holding just that response. Upstream stopped at the response it couldn't
parse and left the rest unread. The next command then read this reply as
its own, so the connection had to be dropped. Now Picacho can ask again on
the same connection, one message at a time, and download the messages it
can't describe whole.

The parsed responses around the unreadable one in the same reply are not
returned (the error holds only the unreadable one): the caller asks again,
for less, as Picacho does.

A response the parser asks more of than its framing found (`Incomplete`
after the retries), and a tagged reply that doesn't parse, are still
errors at once, as before.

### 0003 PREAUTH

`Client::preauthenticated` turns a `Client` into the `Session` of a
connection the server greeted with `* PREAUTH` (RFC 3501 and RFC 9051
§7.1.4): one already in the authenticated state, such as a server that
signed the client in by its TLS client certificate. Upstream could only make
a `Session` through LOGIN or AUTHENTICATE, which such a server refuses. The
caller reads the greeting and decides whether to trust it (Picacho refuses
PREAUTH before STARTTLS, as RFC 9051 §7.1.4 asks).

### 0004 Session sign-in

`Session::authenticate` and `Session::login` sign in again on a connection
whose sign-in the server took back with UNAUTHENTICATE (RFC 8437 §3), so a
new password is used without a new connection and TLS handshake. The
AUTHENTICATE exchange moved from `Client` to `Connection::auth_handshake`,
which `Client::authenticate` still uses unchanged. `Connection::get_ref`
gives the stream underneath, for its TLS channel binding (SCRAM-PLUS).
Upstream could only sign in on a new `Client`.

## Upgrading

```sh
scripts/vendor.sh rebuild imap <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
