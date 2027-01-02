# imap-codec

Upstream: [`imap-codec`](https://crates.io/crates/imap-codec) 2.0.0-alpha.10,
from [duesee/imap-codec](https://github.com/duesee/imap-codec).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright
belongs to Damian Poddebniak and the imap-codec contributors.

`crate/` is the crates.io release with `patches/` applied in order. It needs
the patched [imap-types](../imap-types): patches 0001 to 0005 and 0008 parse
and encode the types its patches of the same names add.

Without these patches a FETCH, STATUS or LIST reply carrying any of this
data doesn't parse at all, so Picacho would lose the whole reply.

## Patches

### 0001 Gmail

`X-GM-MSGID`, `X-GM-THRID` (number64) and `X-GM-LABELS` (a list of labels,
`\Inbox` or an astring) in FETCH replies (`src/extensions/gmail.rs`).

### 0002 OBJECTID

`EMAILID (id)`, `THREADID (id)` or `THREADID NIL` in FETCH replies, and
`MAILBOXID (id)` in STATUS (RFC 8474; `src/extensions/objectid.rs`). A run
of more than 255 id characters is refused.

### 0003 PREVIEW and SAVEDATE

`PREVIEW nstring` (RFC 8970; also with the `(FUZZY)` its drafts had servers
send) and `SAVEDATE date-time` or `SAVEDATE NIL` (RFC 8514) in FETCH
replies.

### 0004 ANNOTATION

`ANNOTATION (entry (attrib value …) …)` in FETCH replies (RFC 5257 §4.4),
values NIL, quoted, literal or literal8; or `ANNOTATION (entry …)`, entries
alone, as a server reports a change (`src/extensions/annotate.rs`). Entries
and attributes are astrings: atoms (`/comment`) are taken too.

### 0005 STATUS APPENDLIMIT

`APPENDLIMIT n` or `APPENDLIMIT NIL` in STATUS (RFC 7889 §4), which a
server listing `APPENDLIMIT` without a number sends for each mailbox's own
limit.

### 0006 LIST-EXTENDED data

A LIST or LSUB reply may carry LIST-EXTENDED's data after the mailbox's
name (RFC 5258 §6): `("CHILDINFO" ("SUBSCRIBED"))` for a `RECURSIVEMATCH`
listing, `("OLDNAME" (…))` after a rename. It is passed over (strings,
atoms and lists of them, nested at most 16 deep), and the name parsed as
before; Picacho reads the data from the reply's text.

### 0007 UIDFETCH

Once a client enables UIDONLY (RFC 9586), the server sends
`* <uid> UIDFETCH (...)` in place of FETCH, numbered by UID, whose items may
leave the UID out. It is read as `Data::Fetch` numbered by the UID, with
`MessageDataItem::Uid` added where missing, so a client reading UID FETCH
replies reads these too. Encoding such a reply gives a FETCH.

### 0008 BINARY origin

`BINARY[section]<origin>` in FETCH replies (RFC 3516 §4.2), as a server
answers a partial `BINARY.PEEK[section]<offset.length>`.

Remove these patches when Picacho moves to an `imap-codec` release that
parses this data.

### 0009 Bounded lists

`src/fetch.rs`, `bounded_list1` in `src/core.rs`. The items of a FETCH answer
and the names in its lists had no limit but the response's size, and each
takes far more memory than on the wire: `UID 1` repeated in 32 MB (a few
tens of kilobytes compressed) took 4.5 GB. One answer now has at most 128
items (a real one under 20), and FLAGS, X-GM-LABELS, PERMANENTFLAGS and
CAPABILITY and a BODY[HEADER.FIELDS] echo at most 10,000 names; ANNOTATION
1,000 entries of 100 values; NAMESPACE, QUOTAROOT and ID 1,000 entries; THREAD
1,000,000 threads. BODYSTRUCTURE is left as it was: its parts and parameters
are the sender's to choose, and no mail may make a mailbox unreadable.
A response past a limit doesn't decode, as any other the grammar doesn't take.

Remove when upstream bounds these lists.

### 0010 Message room

`clear_message` in `src/fragmentizer.rs`. The buffer of the message being
read grows to the largest one (up to the client's response limit) and was
only cleared for the next, so a connection that stays open kept that much
memory: 20 MiB after one large download became 32 MiB held. Room over 64 KiB
is let go of when the next message starts.

Remove when upstream lets it go.

### 0011 Bounded lists, the rest

The lists 0009 left without a limit: METADATA's entries and values, BADCHARSET,
ENABLED, LIST's flags and QUOTA's resources now hold at most 1,000 items, and a
NAMESPACE entry at most 16 extensions of 16 values (each of 1,000 namespaces may
have them). A 31 MB answer of one of them took up to 940 MB. A response past a
limit doesn't decode as that response; a response code is then read as text.

Remove when upstream bounds these lists.

### 0012 Dates without chrono

`date` and `date-time` are parsed into, and written from, imap-types' plain
numbers (its patch 0007): the codec's half of upstream's
[pull request 755](https://github.com/duesee/imap-codec/pull/755). Unlike it,
a zone's minutes above 59 still count, as alpha.10 reads them.

Remove with imap-types' 0007.

## Upgrading

```sh
scripts/vendor.sh rebuild imap-codec <version>
```

Then update the version above and in Picacho's `Cargo.toml`, with
imap-types'.
