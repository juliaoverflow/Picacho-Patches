# imap-proto

Upstream: [`imap-proto`](https://crates.io/crates/imap-proto) 0.10.2, from
[djc/tokio-imap](https://github.com/djc/tokio-imap).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright belongs
to Dirkjan Ochtman and the tokio-imap contributors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Gmail FETCH attributes

Parses Gmail's `X-GM-MSGID` and `X-GM-LABELS` FETCH attributes
(`src/parser/gmail.rs`, `AttributeValue::GmailMsgId` and
`AttributeValue::GmailLabels`). Without them, `imap` 2.4 rejects any response
that carries one, so Picacho could not use Gmail's permanent message ids or
show its labels.

### 0002 Unmodeled untagged data

Keeps untagged NAMESPACE, QUOTA, QUOTAROOT, MYRIGHTS, LISTRIGHTS, ACL, ID and
ENABLED data as `Response::Other` text (`resp_other` in
`src/parser/rfc3501.rs`). `imap` 2.4 otherwise takes any untagged response it
can't parse for the server hanging up.

### 0003 Building as a patched dependency

Two mechanical fixes that the registry build hides with `--cap-lints`: three
`src/macros.rs` arms drop a trailing semicolon in expression position, and
`src/lib.rs` allows warnings.

### 0004 Extension data

`src/parser/extensions.rs`:

- FETCH attributes: Gmail's `X-GM-THRID`, OBJECTID's `EMAILID` and
  `THREADID` (RFC 8474), `PREVIEW` (RFC 8970), `SAVEDATE` (RFC 8514), and
  BINARY's `BINARY[…]` and `BINARY.SIZE[…]` (RFC 3516), as new
  `AttributeValue` variants.
- Untagged `ESEARCH`, `SORT`, `THREAD` and `VANISHED (EARLIER)` are kept as
  `Response::Other` text.
- An unsolicited `VANISHED` (QRESYNC, RFC 7162) is reported as
  `Response::Expunge(0)`: `imap` 2.4 passes expunges on as unilateral data,
  where any other unknown response would end the command as if the server
  had hung up. Sequence number 0 never names a message.

### 0005 IMAP4rev2

`capability_data` accepts a CAPABILITY list naming `IMAP4rev2` (RFC 9051)
without `IMAP4rev1`, as servers speaking only rev2 send it; `IMAP4rev2` stays
a `Capability::Atom`. Upstream refuses such a list, so `imap` 2.4 can't read
these servers' capabilities and the session fails.

### 0006 UIDONLY

`message_data_uidfetch` in `src/parser/rfc3501.rs`: once a client enables
UIDONLY (RFC 9586), the server sends `* <uid> UIDFETCH (...)` in place of
FETCH, numbered by UID, whose attributes may leave the UID out. It is
reported as `Response::Fetch(uid, …)` with `AttributeValue::Uid(uid)` added
where missing, so `imap` 2.4's `uid_fetch` and `uid_store` read it as a UID
FETCH reply (and pass it over as unilateral data elsewhere). Without it,
`imap` takes the response for the server hanging up.

### 0007 STATUS=SIZE and URLAUTH

`StatusAttribute::Size(u64)`: STATUS=SIZE (RFC 8438) reports a mailbox's size
in octets, in STATUS and LIST-STATUS replies. Untagged `GENURLAUTH` and
`URLFETCH` (URLAUTH, RFC 4467) are kept as `Response::Other` text, as patch
0002 keeps others. Without them, `imap` 2.4 can't read these replies, and
Picacho can't add up storage on servers without QUOTA, or have its outgoing
server fetch a message it filed (BURL).

### 0008 Literals in extension replies

`resp_other` reads the rest of an extension's untagged reply with
`other_text`, which keeps each literal (`{n}`, `{n+}` and literal8's `~{n}`,
RFC 9051 §4.3, RFC 3516) whole with the lines it spans, and is Incomplete
until the literal and the rest of its line have arrived. Upstream's text
ended at the first CRLF, so a literal (a NAMESPACE prefix, an ID value, an
ACL identifier) cut the reply short, and `imap` 2.4 failed the command on
the literal's bytes. A reply whose literal isn't UTF-8 is
`Response::OtherBytes` rather than refused, so the session stays in step;
a size no memory could hold is an error, not a wait.

### 0009 APPENDLIMIT in STATUS

`StatusAttribute::AppendLimit(Option<u64>)`: STATUS's `APPENDLIMIT n` or
`APPENDLIMIT NIL` (RFC 7889 §4), which a server listing `APPENDLIMIT`
without a number sends for each mailbox's own limit. Without it, that reply
ends the session.

### 0010 METADATA entries

`src/parser/rfc5464.rs`: any well-formed `/shared/…` or `/private/…` entry
(RFC 5464 §3.2: components of entry-component characters, no empty one) is
taken, not only `/shared/admin`, `…/comment` and `…/vendor/…`; IMAPSIEVE's
`/shared/imapsieve/script` (RFC 6785) and FILTERS' `/private/filters/…`
(RFC 5466) failed the whole command. The mailbox is an astring (an atom or
a literal too, and a name that isn't UTF-8 is refused instead of
panicking); quoted values have their escapes undone, literal8 values are
read, and a value that isn't UTF-8 has its bad bytes replaced instead of
panicking.

### 0011 FETCH ANNOTATION

`AttributeValue::Annotation(Vec<AnnotationEntry>)` in
`src/parser/extensions.rs`: FETCH's `ANNOTATION` item (ANNOTATE, RFC 5257
§4.4), each entry with its attributes and values (`value.priv`,
`value.shared`…; NIL, quoted with escapes undone, literal or literal8), or
only the entries' names, as a server reports a change. Without it, `imap`
2.4 fails the command that hears one.

### 0012 MAILBOXID in STATUS

`StatusAttribute::MailboxId(String)`: STATUS's `MAILBOXID (id)` (OBJECTID,
RFC 8474 §4.1), in STATUS and LIST-STATUS replies, so a folder's permanent
id comes with the listing and a rename made by another client is caught
there. The id is 1 to 255 objectid characters (letters, digits, `-`, `_`);
a longer run is refused as soon as its 256th character arrives rather than
waited on. Without it, a reply carrying MAILBOXID ends the session.

### 0013 Unknown counts in BODYSTRUCTURE

`body-fld-octets` and `body-fld-lines` may be `-1`, which reads as 0.
Outlook sends -1 for a count it doesn't know. It does this when it
describes a multipart message as a single part, as in
`("multipart" "byteranges" ("boundary" "…") NIL NIL "7BIT" -1 NIL NIL NIL NIL)`.
RFC 3501's `number` is unsigned, so the whole FETCH response was rejected
and the message couldn't be described. Only `-1` is read this way; other
negative numbers are still refused. A 0 can therefore mean "unknown": code
that sizes downloads from `octets` or `lines` must not take it for an empty
part (Picacho reads neither).

### 0014 CONVERT replies

Untagged `CONVERSION` and `n CONVERTED` (CONVERT, RFC 5259 §5.2 and §6) are
kept as `Response::Other` text, or `Response::OtherBytes` where the
converted part isn't UTF-8, with their literals whole (patch 0008). A
FETCH still parses as one. Without it, `imap` 2.4 can't read a CONVERT
reply, and Picacho can't preview attachments its server converts.

### 0015 STATUS DELETED

STATUS's `DELETED` and `DELETED-STORAGE` (RFC 9208 §4.2: how many messages
are marked `\Deleted`, and the storage they take, in KiB) parse as
`StatusAttribute::Deleted` and `StatusAttribute::DeletedStorage`. Without it
a STATUS reply carrying either fails to parse, which ends the session, so
Picacho asks only where the parser reads them (`reads_status_deleted`).

### 0016 LIST-EXTENDED data

A LIST or LSUB reply may carry LIST-EXTENDED's data after the mailbox's
name (RFC 5258 §6, `mbox-list-extended`): `("CHILDINFO" ("SUBSCRIBED"))` for
a `RECURSIVEMATCH` listing, `("OLDNAME" (…))` after a rename. It is passed
over (atoms, quoted strings and lists of them, nested at most 16 deep; a
literal there isn't taken), and the name parsed as before; the reply's text
keeps the data for Picacho to read (`list_children_subscribed`). Without it,
such a reply fails to parse and the listing fails.

Remove these patches when Picacho moves to an `imap`/`imap-proto` release that
parses this data.

## Upgrading

```sh
scripts/vendor.sh rebuild imap-proto <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
