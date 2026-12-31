# android-native-keyring-store

Upstream: [`android-native-keyring-store`](https://crates.io/crates/android-native-keyring-store)
2.0.0, from
[open-source-cooperative/android-native-keyring-store](https://github.com/open-source-cooperative/android-native-keyring-store).
License: MIT or Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`).
Copyright belongs to the keyring developers, André Puel, Dan Brotsky and the
crate's contributors.

`crate/` is the crates.io release with `patches/` applied in order. The crate's
code builds only for Android; on another system, `cargo check -q --target
aarch64-linux-android` checks it.

## Patches

Both are upstream's own commits
([#80](https://github.com/open-source-cooperative/android-native-keyring-store/pull/80),
merged 30 December 2026), under the crate's license.
`SharedPreferences.Editor.commit()` changes the values in memory, then writes
the file, and returns false where the write fails (a full phone). The crate
threw that answer away: a secret counted as saved, was read back from memory,
and was gone once the app ended. Now it is an error
(`AndroidKeyringError::CommitFailed`, a `PlatformFailure`).

A read in the same process still gives what didn't reach the file.

### 0001 Failed commits of an entry

`set_secret` and `delete_credential`. Upstream commit
`db5b200922a5043802763cce3e1a1ecfff615737` by Meriç Aşkın.

### 0002 Failed commits of the store

The store's configuration, its sealed data key and a stale one's removal.
Upstream commit `ee68ecd4d15509004f6df5f3a00ff1535208625a` by Meriç Aşkın.

## Upgrading

Remove this folder with the first release after 2.0.0, which has both
commits, and the entry in Picacho's `[patch.crates-io]`.
