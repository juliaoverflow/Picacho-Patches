# imap-types

Upstream: [`imap-types`](https://crates.io/crates/imap-types) 2.0.0-alpha.8,
from [duesee/imap-codec](https://github.com/duesee/imap-codec).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright
belongs to Damian Poddebniak and the imap-codec contributors.

`crate/` is the crates.io release with `patches/` applied in order. The
types the patched [imap-codec](../imap-codec) parses into; each patch here
has its parser there under the same name.

## Patches

### 0001 Gmail

`MessageDataItem::GmailMsgId`, `GmailThrId` and `GmailLabels`: Gmail's
`X-GM-MSGID`, `X-GM-THRID` and `X-GM-LABELS` FETCH items (X-GM-EXT-1),
each label a `GmailLabel`: one of Gmail's own (`\Inbox`, written as a flag)
or the user's (an astring).

### 0002 OBJECTID

`extensions::objectid::ObjectId`, 1 to 255 letters, digits, `-` and `_`
(RFC 8474 §4), and `MessageDataItem::EmailId`, `MessageDataItem::ThreadId`
(`None` for NIL) and `StatusDataItem::MailboxId` (with
`StatusDataItemName::MailboxId`).

### 0003 PREVIEW and SAVEDATE

`MessageDataItem::Preview` (RFC 8970, an nstring) and
`MessageDataItem::SaveDate` (RFC 8514, a date-time or NIL).

### 0004 ANNOTATION

`MessageDataItem::Annotation`: ANNOTATE's FETCH item (RFC 5257 §4.4), each
`AnnotationEntry` with its attributes and values (an nstring or literal8),
or named alone, as a server reports a change.

### 0005 STATUS APPENDLIMIT

`StatusDataItem::AppendLimit` (`None` for NIL) and
`StatusDataItemName::AppendLimit` (RFC 7889 §4).

### 0006 BINARY origin

`MessageDataItem::Binary` has an `origin`: where the data starts in the
decoded part when only some of it was asked for (`BINARY[1]<0>`, RFC 3516
§4.2).

Remove these patches when Picacho moves to an `imap-types` release that has
these types.

### 0007 Dates without chrono

RUSTSEC-2026-0543: chrono is unmaintained. `datetime::DateTime` and
`datetime::NaiveDate` are plain numbers, built with `new` and read with
`date`, `hour`, `minute`, `second`, `offset_minutes`, `year`, `month` and
`day`, named as upstream's
[pull request 755](https://github.com/duesee/imap-codec/pull/755) has them;
`DateTime::timestamp` gives Unix seconds. Gone are the conversions from and
`AsRef` of chrono's types, `validate` and `unvalidated`. Equality and hashes
go by the instant, and `serde` reads and writes the same texts as before (it
reads RFC 3339, not every text chrono read).

Remove when upstream drops chrono
([issue 752](https://github.com/duesee/imap-codec/issues/752)).

## Upgrading

```sh
scripts/vendor.sh rebuild imap-types <version>
```

Then update the version above and in Picacho's `Cargo.toml`, with
imap-codec's.
