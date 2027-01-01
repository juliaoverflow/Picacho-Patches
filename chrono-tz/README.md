# chrono-tz

Upstream: [`chrono-tz`](https://crates.io/crates/chrono-tz) 0.10.4, from
[chronotope/chrono-tz](https://github.com/chronotope/chrono-tz).
License: MIT OR Apache-2.0 (`LICENSE`). Copyright belongs to the chrono-tz
authors. The time zone data in `tz/` is IANA's, in the public domain
(`crate/tz/LICENSE`).

`crate/` is the crates.io release with `patches/` applied in order. Picacho uses
it for named time zones, directly and through rrule, safe_email_bridge and
protected_email_bridge.

## Patches

### 0001 IANA 2026f

`tz/` and `src/prebuilt/`. The release has the data of IANA 2025b. Since then
British Columbia, Alberta, the Northwest Territories and Manitoba stopped
changing their clocks, Morocco went back to UTC+0, and Cuba stays on UTC-4
through 7 November 2027. No code is changed: the data files are IANA's as
released, and `src/prebuilt/` is what the crate's own `codegen` test writes
from them.

Upstream no longer updates the data (RUSTSEC-2026-0555). Remove this crate when
Picacho and its bridge crates no longer depend on chrono-tz.

## A newer IANA release

Check <https://data.iana.org/time-zones/tzdb/NEWS> for the latest version. From
the repository's root:

```sh
V=2026g   # the new version
repo=$PWD work=$(mktemp -d)
cd "$work"
curl -sSfLO "https://data.iana.org/time-zones/releases/tzdata$V.tar.gz"
curl -sSfLO "https://data.iana.org/time-zones/releases/tzdata$V.tar.gz.asc"
# Paul Eggert's key; the fingerprint must be the one below.
gpg --keyserver hkps://keys.openpgp.org --recv-keys 7E3792A9D8ACF7D633BC1588ED97E90E62AA7E34
gpg --verify "tzdata$V.tar.gz.asc" "tzdata$V.tar.gz"   # "Good signature"
mkdir iana && tar -xzf "tzdata$V.tar.gz" -C iana

cp -R "$repo/chrono-tz/crate" gen
data="africa antarctica asia australasia backward etcetera europe northamerica southamerica NEWS LICENSE"
for f in $data; do cp "iana/$f" gen/tz/; done
cd gen
cargo test -q --locked --test codegen   # fails once: "prebuilt files changed -- updated"
cargo test -q --locked                  # passes

cd "$repo"
rm chrono-tz/patches/0001-*.patch
scripts/vendor.sh rebuild chrono-tz
for f in $data; do cp "$work/gen/tz/$f" chrono-tz/crate/tz/; done
cp "$work"/gen/src/prebuilt/{directory,timezones}.rs chrono-tz/crate/src/prebuilt/
scripts/vendor.sh save chrono-tz "iana-$V" "Time zone data of IANA $V"
scripts/vendor.sh check chrono-tz
```

Then name the version above and in the table of the top README. In Picacho, set
`rev` for chrono-tz in `Cargo.toml` to the new commit and run
`cargo update -p chrono-tz`, and set `TZ_DATA` in `scripts/check-advisories.py`
to the new version and its date (`NEWS`).
