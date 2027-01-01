# accesskit_unix

Upstream: [`accesskit_unix`](https://crates.io/crates/accesskit_unix)
0.22.1, AccessKit's AT-SPI adapter for Linux (the version GPUI pins), from
[AccessKit/accesskit](https://github.com/AccessKit/accesskit).
License: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright
belongs to the AccessKit Authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 zbus 6

On zbus 6 in place of zbus 5, and on [atspi](https://github.com/odilia-app/atspi)'s
main (`b2204b7`), which uses it and isn't released. zbus 6 runs a
connection's work itself, so `src/executor.rs` goes and the adapter's thread
stays in `zbus::block_on`. The `tokio` feature turns zbus's on too.

What a screen reader is told was compared with upstream's: the same objects,
properties, methods and signals. A value of the wrong type written to a
property is refused as `InvalidArgs`, where zbus 5 said
`org.freedesktop.zbus.Error`.

Remove with an AccessKit release on zbus 6
([AccessKit/accesskit#927](https://github.com/AccessKit/accesskit/issues/927))
that GPUI takes, together with `accesskit_atspi_common`.

## Upgrading

```sh
scripts/vendor.sh rebuild accesskit_unix <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
