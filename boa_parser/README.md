# boa_parser

Upstream: [`boa_parser`](https://crates.io/crates/boa_parser) 0.22.0, from
[boa-dev/boa](https://github.com/boa-dev/boa) (`core/parser`).
License: Unlicense OR MIT (`LICENSE-UNLICENSE`, `LICENSE-MIT`). Copyright
belongs to the Boa authors.

`crate/` is the crates.io release with `patches/` applied in order. Picacho
runs proxy auto-configuration (PAC) files with it (`sync/proxy/pac.rs`).

## Patches

### 0001 ICU4X 2.4

`Cargo.toml`: `icu_properties` takes 2.4, where upstream pins `~2.3`. parley 0.14
(Blitz 0.3.0-beta.7) needs ICU4X 2.4, and Cargo allows one 2.x version of
each ICU4X crate, so the pin kept Blitz back. No code changes: Boa's use of
the crate is the same in 2.4.

Remove when upstream accepts ICU4X 2.4.

## Upgrading

```sh
scripts/vendor.sh rebuild boa_parser <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
