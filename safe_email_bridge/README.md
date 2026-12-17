# safe_email_bridge

Upstream: [pinaltech/Protected-Email-Bridge](https://github.com/pinaltech/Protected-Email-Bridge),
its `crates/safe_email_bridge`, at the commit in `UPSTREAM`. License: MIT
(`LICENSE`, the repository's).

`crate/` is that commit with `patches/` applied in order. Picacho uses it for
Tuta Mail, calendars, contacts and Tuta Drive.

## Patches

### 0001 Standalone manifest

The workspace's package fields and dependency versions (and features) written
into the crate's own manifest, so it builds outside its workspace. Nothing
else changes.

### 0002 Streamed uploads

Drive files can be uploaded from an `UploadSource` a blob (10 MiB) at a time
(`BlobClient::upload_from`, `DriveClient::upload_from`; `BytesSource` for
bytes in memory), so a large file is never held whole. On a 403 the write
token is renewed and only the refused blob is sent again, as Tuta's own
clients do. A source that ends before its length, or holds more, is an
error. Drive item names over 4943 bytes (what still fits the service's
5000-byte value once encrypted) are refused, as Tuta's clients refuse them.

### 0003 Share links as Tuta writes them

Share links are written as Tuta's web app writes them: every value
form-encoded (the URL standard's `URLSearchParams`). Upstream wrote raw
base64, whose `+` Tuta's web app reads as a space, so about half of all
links didn't open there. Links are read as the web app reads them:
percent-decoded, base64url accepted (and raw base64, as upstream wrote it).
A share's owner can read its link and password back from the share record
(`owner_share_link`, `DriveClient::share_info`), as Tuta's apps manage a
share, so a link can be shown again or changed after it was sent.

### 0004 Received invitations, bounded

`GroupClient::received_invitations_up_to(most)` reads the user's pending
group invitations in pages of at most 100 (`INVITATION_PAGE`), reading at
most `most`, and leaves out one that can't be decrypted or lacks a part
rather than failing the rest; upstream's `received_invitations` reads the
whole list and fails on one bad entry. `received_invitation(id)` reads one
by its id, `None` once it's answered or where it isn't in the user's list,
so answering doesn't read the list again. Upstream's reader is unchanged.

## Upgrading

Change `commit` in `UPSTREAM`, then run `scripts/vendor.sh rebuild safe_email_bridge`.
Patch 0001 has to be made again by hand when the workspace's versions change.
