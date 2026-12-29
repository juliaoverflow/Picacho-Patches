# outlook-pst

Upstream: [`outlook-pst`](https://crates.io/crates/outlook-pst) 1.2.0, from
[microsoft/outlook-pst-rs](https://github.com/microsoft/outlook-pst-rs).
License: MIT (`LICENSE-MIT`). Copyright belongs to Microsoft.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
imports Outlook's PST files with it
(`src/manage/importers/outlook.rs`); such a file comes from anyone who gives
the person one.

## Patches

### 0001 Limits

A file says how its blocks and pages link. Upstream followed them without
asking: a block that lists itself ran out of stack (which ends the process),
a tree naming one block again and again read a file of 45 KB as 17 GB, and a
list "of 4,294,967,295 members" reserved 68 GB.

- A data tree's and a sub-node tree's blocks, and B-tree pages, must lead
  down a level (XXBLOCK, XBLOCK, data; SIBLOCK, SLBLOCK).
- A heap tree's pages are followed once each.
- A new module, `limits`, holds process-wide limits an application sets:
  `max_tree_bytes` (default 512 MiB; a data tree, with a bound on its blocks
  that follows from it), `max_object_bytes` (default 1 GiB; what the values
  of one store, folder, message, attachment or table take together) and
  `max_table_rows` (default 4 million). Past them reading fails as it does
  for a damaged file. A folder's table past them is, as for any table that
  can't be read, not there.
- Nothing is allocated from a count or size in the file before the data is
  read: offsets and values of lists, the named property map's strings.

Not covered: the writing side of the crate, which Picacho doesn't use.

### 0002 A list of GUIDs

`PtypMultipleGuid` is a packed array like the other multi-valued types of a
fixed size (MS-PST 2.3.3.4.1), and was read with a count in front: a real
list's first four bytes became the count. The reading is the one of
[`outlook-pst-ost`](https://crates.io/crates/outlook-pst-ost) 1.3.0 (MIT,
Copyright Microsoft and its authors).

### 0003 Real files that didn't open

From `outlook-pst-ost` 1.2.0 (MIT):

- A heap page whose `HNPAGEMAP.cFree` disagrees with its allocation table is
  accepted (reading never uses it; the EDRM Enron PSTs carry stale ones).
- A message node with no sub-node tree (`bidSub` 0, as Outlook writes a
  message with no recipients and no attachments) opens without them.

Not taken from it: the 4 KiB layout of Outlook 2013 and later OST files
(undocumented in MS-PST), which would let those caches of Exchange mailboxes
be imported.

## Tests

```sh
cargo test --test limits
```

Remove the patches when upstream bounds its reading and takes the fixes.

## Upgrading

```sh
scripts/vendor.sh rebuild outlook-pst <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
