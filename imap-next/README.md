# imap-next

Upstream: [`imap-next`](https://crates.io/crates/imap-next) 0.3.4, from
[duesee/imap-next](https://github.com/duesee/imap-next).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright
belongs to Damian Poddebniak and the imap-next contributors.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
drives its `Client` over its own stream (without the `stream` feature), on
the patched [imap-codec](../imap-codec) and [imap-types](../imap-types).

## Patches

### 0001 Raw commands

`Client::enqueue_raw_command(tag, fragments)` sends a command the caller
encoded: its lines and literals, as imap-codec's `Encoded` yields them. A
synchronizing literal waits for the server's continuation request, as for
typed commands, and LITERAL+ literals go at once. `Event::RawCommandSent`
and `Event::RawCommandRejected` report it. Upstream could only send what
imap-types models, and Picacho sends many commands it doesn't (NOTIFY,
CONVERT, URLFETCH, GENURLAUTH, SETACL, CATENATE, `SEARCH RETURN (…)`…).

### 0002 Literal refused with NO

A server may refuse a command with NO instead of asking for its literal
(RFC 9051 §7.5: an APPEND too big, `[TOOBIG]`). Upstream ended the command
only on BAD; on NO it went on waiting for a continuation request that never
came, and every command queued after it waited behind it. Now any tagged
reply to the command ends it (`CommandRejected`, `RawCommandRejected`).

### 0003 Received bytes

`Client::received_bytes` gives the bytes of the response the last event or
error came from, lines and literals as the server sent them. Picacho reads
the replies imap-types has no model of (NAMESPACE, MYRIGHTS, ACL,
ESEARCH…) from them, and the data it drops (LIST-EXTENDED's CHILDINFO).
Upstream only gave a response's bytes when it couldn't decode it.

Remove these patches when Picacho moves to an `imap-next` release that does
this.

## Upgrading

```sh
scripts/vendor.sh rebuild imap-next <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
