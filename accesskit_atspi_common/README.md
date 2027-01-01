# accesskit_atspi_common

Upstream: [`accesskit_atspi_common`](https://crates.io/crates/accesskit_atspi_common)
0.19.1, what AccessKit tells AT-SPI (the version `accesskit_unix` 0.22
takes), from [AccessKit/accesskit](https://github.com/AccessKit/accesskit).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`), with code
derived from Chromium under `LICENSE.chromium`. Copyright
belongs to the AccessKit Authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 zbus 6

The wire types and derives come from zbus 6 in place of zvariant 5, and
`atspi-common` from [atspi](https://github.com/odilia-app/atspi)'s main
(`b2204b7`), which uses zbus 6 and isn't released.

Remove with `accesskit_unix`'s patch.

## Upgrading

```sh
scripts/vendor.sh rebuild accesskit_atspi_common <version>
```

Keep it in step with `accesskit_unix`, then update the version above and in
Picacho's `Cargo.toml`.
