# Picacho Patches

Third-party crates that [Picacho](https://github.com/pinaltech/Picacho) (and
[Picacho Server](https://github.com/pinaltech/Picacho-Server)) use
with small patches, pulled in through Cargo's `[patch.crates-io]` (gpui-mobile,
which crates.io doesn't carry, as a Git dependency).

| Software | Patches |
| --- | --- |
| [blitz-dom](blitz-dom) 0.3.0-beta.7 | Tables restacked for narrow screens; text selection hit where it is painted; blocks in tables; email legacy attributes; media device pixel ratio; reduced motion and contrast preferences; SVG images stay inside; inline SVG text stays text, and an SVG's pictures share a pixel budget |
| [blitz-paint](blitz-paint) 0.3.0-beta.7 | Inline gradient backgrounds; anonymous table rows; SVG image layers |
| [boa_engine](boa_engine) 0.22.0 | ICU4X 2.4 accepted |
| [boa_parser](boa_parser) 0.22.0 | ICU4X 2.4 accepted |
| [fcm_receiver_rs](fcm_receiver_rs) `fc43098` | Android messaging tokens use the Firebase installation ID and auth token; received messages are acknowledged, so they aren't delivered again |
| [gpui-base](gpui-base) 0.13.0 | Arrow keys follow the text's direction; monospace defaults on iOS and Android |
| [gpui-component](gpui-component) 0.13.0 | Window resize edges over the content; inputs in right-to-left windows |
| [gpui-pre](gpui-pre) 0.3.16 | Backdrop blur primitive; right-to-left layouts and bidirectional text; nested synthetic accessibility nodes, and test windows that act as a screen reader; live regions (`aria_live`, `aria_atomic`, `aria_busy`); Roboto in the fallback stack (Android) |
| [gpui-pre-wgpu](gpui-pre-wgpu) 0.3.16 | Backdrop blur in the wgpu renderer |
| [gpui-pre-windows](gpui-pre-windows) 0.3.16 | Right-to-left paragraphs laid out from the right |
| [gpui-mobile](gpui-mobile) `391d8b5` | Builds against gpui-pre 0.3.16 (and its accesskit 0.25); iOS refresh interval; password keyboard; iOS strings; iOS multiple windows (iPad scenes) |
| [hayro](hayro) 0.10.0 | Soft mask, glyph and outline caches kept to a number of entries (soft masks also to 64 MiB) |
| [hayro-interpret](hayro-interpret) 0.10.0 | Images over the pixel limit aren't decoded |
| [hayro-syntax](hayro-syntax) 0.10.0 | Limits on decoded stream sizes and image pixels (and hayro-jbig2's memory limit) |
| [imap](imap) 2.4.1 | Responses read whole by their literals' sizes and parsed once (not again after every line); the rest of a reply read after one that doesn't parse; sessions greeted with PREAUTH; signing in again after UNAUTHENTICATE |
| [imap-proto](imap-proto) 0.10.2 | Gmail FETCH attributes; unmodeled untagged data; builds as a patched dependency; extension data (thread/email ids, PREVIEW, SAVEDATE, BINARY, ESEARCH, SORT, THREAD, VANISHED); IMAP4rev2-only servers; UIDONLY's UIDFETCH; STATUS=SIZE and URLAUTH; literals in extension replies; STATUS APPENDLIMIT; any METADATA entry; FETCH ANNOTATION; STATUS MAILBOXID; unknown (-1) BODYSTRUCTURE counts; CONVERT replies; STATUS DELETED and DELETED-STORAGE; LIST-EXTENDED data after the name |
| [mail-auth](mail-auth) 0.17.1 | Authentication-Results entries for methods the crate doesn't build (Picacho Server's `bimi`), also in ARC seals |
| [mac-notification-sys](mac-notification-sys) 0.6.16 | Notifications answered by a callback (on the main queue) rather than a waiting thread each |
| [native-tls](native-tls) 0.2.18 | The negotiated TLS version and cipher suite (`negotiated_protocol`, `negotiated_cipher`) |
| [reqwest](reqwest) 0.13.5 | The negotiated TLS version and cipher suite in `TlsInfo` with native-tls |
| [schannel](schannel) 0.1.31 | The negotiated protocol and cipher suite, for native-tls |
| [stylo_derive](stylo_derive) 0.25.0 | ToCss explicit error type |
| [wasm_thread](wasm_thread) 0.3.3 | No `eval` (strict content security policies) |
| [webauthn-authenticator-rs](webauthn-authenticator-rs) 0.6.3 | The `hmac-secret` extension on makeCredential and getAssertion, also through Windows' WebAuthn API; cancellable Windows Hello operations |

Each folder has the crate (`crate/`), its patches, its license and a README.
A folder with an `UPSTREAM` file takes its crate from a Git commit rather
than a crates.io release.

All rights to this software belong to its original authors. Each crate keeps
its upstream license, found in its folder; the patches are offered under the
same license.
