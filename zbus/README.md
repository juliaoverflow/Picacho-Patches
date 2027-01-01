# zbus

Upstream: [`zbus`](https://crates.io/crates/zbus) 6.12.0, D-Bus in Rust, from
[z-galaxy/zbus](https://github.com/z-galaxy/zbus).
License: MIT (`LICENSE-MIT`). Copyright belongs to Zeeshan Ali Khan et al.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Flatpak's older D-Bus proxy

A Flatpak's programs reach D-Bus through `xdg-dbus-proxy`. Before its 0.1.6
(Ubuntu 22.04 and 24.04 and Debian 12 have older ones) it hangs up on a client
that sends ahead during the handshake, and on one whose messages arrive out of
the order of their serial numbers. zbus 5 waited for each answer and sent each
message in one turn there; zbus 6.0 dropped both and asks for 0.1.6. Without
them nothing of a Flatpak reaches D-Bus on those systems: keychain, portals,
notifications, screen readers.

The patch brings both back where `FLATPAK_ID` is set, and only there. A
`PropertiesChanged` signal doesn't take the turn, as it could wait on the
object server for good: an interface that sends one in a Flatpak needs its own
care.

Tried against proxies 0.1.4, 0.1.5 (with Ubuntu's patches) and 0.1.6, with 1, 8
and 32 threads on one connection.

Remove when no system the Flatpak runs on has a proxy before 0.1.6.

## Upgrading

```sh
scripts/vendor.sh rebuild zbus <version>
```

Then update the version above and in Picacho's `Cargo.toml`.
