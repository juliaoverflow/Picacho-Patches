# gpui_platform_linux

Upstream: [`gpui_platform_linux`](https://crates.io/crates/gpui_platform_linux)
0.3.0, GPUI's Linux platform, from
[zed-industries/gpui](https://github.com/zed-industries/gpui).
License: Apache-2.0 (`LICENSE-APACHE`). Copyright belongs to Zed Industries
and the gpui authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 ashpd 0.14

The desktop portals' client in the version that is on zbus 6, as GPUI's main
has it: one flag's new name, and the builders that no longer return a result.

Remove with the next GPUI release.

## Upgrading

```sh
scripts/vendor.sh rebuild gpui_platform_linux <version>
```

Keep it in step with `gpui`, then update the version above and in
Picacho's `Cargo.toml`.
