# mail-auth

Upstream: [`mail-auth`](https://crates.io/crates/mail-auth) 0.15.1, from
[stalwartlabs/mail-auth](https://github.com/stalwartlabs/mail-auth).
License: Apache-2.0 OR MIT (`Apache-2.0.txt`, `MIT.txt`). Copyright belongs
to Stalwart Labs LLC.

`crate/` is the crates.io release with `patches/` applied in order. Used by
[Picacho Server](https://github.com/pinaltech/Picacho-Server).

## Patches

### 0001 Raw results

`AuthenticationResults::with_raw_result` and `set_raw_result` add a method
entry the crate doesn't build itself (Picacho Server's `bimi`, from the BIMI
draft) to the header. Upstream had no way to, so such an entry could only be
appended to the rendered header, and was missing from the
`ARC-Authentication-Results` an `ArcSealer` writes from the same builder.
An entry is refused (nothing is added) when the method isn't a method name
or the entry holds a CR, LF or other control character, a `;` outside a
quoted string, a quoted string or comment left open, a `)` closing no
comment, or a `\` outside a quoted string or comment. Comments are read as
header parsers read them (a `"` inside one is an ordinary character), so an
entry can't split the header, add entries of its own (`pass (") ;
dmarc=pass (")`), or hide the entries added after it in a comment it leaves
open.

Remove this patch when Picacho Server moves to a `mail-auth` release that
can add entries for other methods.

## Upgrading

```sh
scripts/vendor.sh rebuild mail-auth <version>
```

Then update the version above and in Picacho Server's `Cargo.toml`.
