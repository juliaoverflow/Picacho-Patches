# protected_email_bridge

Upstream: [pinaltech/Protected-Email-Bridge](https://github.com/pinaltech/Protected-Email-Bridge)
0.1.0, at the commit in `UPSTREAM`. License: MIT (`LICENSE`).

`crate/` is that commit with `patches/` applied in order. Picacho uses it as
its Proton Mail client (API, Drive, Pass and push registration), without the
bridge's IMAP and SMTP listeners.

## Patches

### 0001 Request proxy

`ClientOptions::proxy` gives the API client's requests a proxy (a
`reqwest::Proxy`, which with `Proxy::custom` may choose one per request),
and `ApiClient::proxy` hands it to the clients that serve the same session:
file storage's (Drive blocks), which has no session headers and was built
with reqwest's defaults. Upstream's clients always followed the system's
proxy, so Picacho couldn't send a Proton account through Tor or through the
proxy chosen for it in Settings → Network. Without a proxy given, nothing
changes.

## Upgrading

Change `commit` in `UPSTREAM`, then run
`scripts/vendor.sh rebuild protected_email_bridge`.
