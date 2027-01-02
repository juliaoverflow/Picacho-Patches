# Picacho Patches

Third-party crates that [Picacho](https://github.com/pinaltech/Picacho) (and
[Picacho Server](https://github.com/pinaltech/Picacho-Server)) use
with small patches, pulled in through Cargo's `[patch.crates-io]` (gpui-mobile,
which crates.io doesn't carry, as a Git dependency).

Third-party crates only. PinalTech's own libraries (`safe_email_bridge`,
`protected_email_bridge`) are changed in their own repository, never
patched here.

| Software | Patches |
| --- | --- |
| [accesskit_android](accesskit_android) 0.7.5 | Android: turning the last accessibility service off no longer ends the app |
| [android-native-keyring-store](android-native-keyring-store) 2.0.0 | A secret Android couldn't write to storage is an error, not a save (upstream's fix, until its next release) |
| [anyrender_svg](anyrender_svg) 0.17.0 | Recording an SVG into a scene is charged to a budget |
| [blitz-dom](blitz-dom) 0.3.0-beta.8 | Tables restacked for narrow screens; text selection hit where it is painted; blocks in tables; email legacy attributes; media device pixel ratio; reduced motion and contrast preferences; SVG images stay inside; inline SVG text stays text, and an SVG's pictures share a pixel budget; huge table spans no longer panic; pictures kept no larger than shown, and shrunk by the area each pixel covers; 16 picture layers for an element; a budget for the text a style sheet writes; a node's place among its siblings looked up, not searched; numbered items in one another laid out once, lists starting before 1 don't overflow, and reversed lists count down; a watch that ends styling and layout that take too long or hold too much |
| [blitz-paint](blitz-paint) 0.3.0-beta.8 | Inline gradient backgrounds; anonymous table rows; SVG image layers; a budget for gradients, shadows, text decorations and repeated SVG pictures, clip paths and filters; shrunk pictures; inline `background-clip: text`; lines far from what is painted passed over; a document given up by its watch is painted no further |
| [boa_engine](boa_engine) 0.22.0 | ICU4X 2.4 accepted |
| [boa_parser](boa_parser) 0.22.0 | ICU4X 2.4 accepted |
| [chrono-tz](chrono-tz) 0.10.4 | Time zone data of IANA 2026f, for 2025b's |
| [cosmic-text](cosmic-text) 0.19.0 | Font fallback linear in a word's length; a missing character looked for only in faces that have it; a shape cache that tells directions apart and stays bounded; text in separate letters drawn with fonts that have only whole characters; `fontdb` 0.24 |
| [fcm_receiver_rs](fcm_receiver_rs) `fc43098` | Android messaging tokens use the Firebase installation ID and auth token; received messages are acknowledged, so they aren't delivered again; no unused audio dependency; current reqwest and crypto crates |
| [gpui](gpui) 0.3.0 | Backdrop blur primitive; right-to-left layouts and bidirectional text; nested synthetic accessibility nodes, and test windows that act as a screen reader; live regions (`aria_live`, `aria_atomic`, `aria_busy`); Roboto in the fallback stack (Android); a window's glyphs held to a budget; text lines out of view aren't painted; text laid out while fonts are read laid out again; a long line's caret positions kept with it and found by search; painting and wrapping mixed-direction text in proportion to its style runs; a decoder that panics gives an error, and an animation stops at its first bad frame; `usvg` 0.51, and SVGs held to a budget and reading no files; one scroll area moves at a time; a claimed pinch takes its fingers over; one scale enlarges all text |
| [gpui-base](gpui-base) 1.1.0 | Arrow keys follow the text's direction; monospace defaults on iOS and Android; rows out of view aren't measured; link targets only near what shows, the focused link and the text's ends (all for a screen reader), and Tab scrolls to them; HTML read by html5ever 0.40; text fields, bouncing areas, virtual lists and scroll masks follow `gpui`'s one scroll area at a time; text not scaled twice by `gpui`'s one scale |
| [gpui-component](gpui-component) 1.1.0 | Window resize edges over the content; inputs in right-to-left windows; `resvg` 0.51 |
| [gpui_renderer_wgpu](gpui_renderer_wgpu) 0.3.0 | Backdrop blur in the wgpu renderer; shaped words kept, to a bound; Vulkan alone where it has a graphics card; a line of many paragraphs shaped in proportion to its font runs; colour faces told without `ttf-parser` |
| [gpui_platform_windows](gpui_platform_windows) 0.3.0 | Right-to-left paragraphs laid out from the right |
| [gpui-mobile](gpui-mobile) `a6d4262` | Password keyboard; iOS strings; iOS multiple windows (iPad scenes); iOS launch window; Android's text system says when fonts are read; iOS pinch steps as `PinchEvent` documents them; the phone's text size reported |
| [hayro](hayro) 0.10.0 | Soft mask, glyph and outline caches kept to a number of entries (soft masks also to 64 MiB); a page can be held to a budget or given up on |
| [hayro-interpret](hayro-interpret) 0.10.0 | Images over the pixel limit aren't decoded; a page can be held to a budget or given up on |
| [hayro-syntax](hayro-syntax) 0.10.0 | Limits on decoded stream sizes and image pixels (and hayro-jbig2's memory limit), and a watch that ends a page, or the opening of a document, that holds too much or is no longer wanted; a bound on pages; inline images read within the watch, without nesting |
| [hickory-net](hickory-net) 0.26.4 | DNS over QUIC: queries padded, DoQ's error codes, new sessions after an address change, silent servers left alone, connections about to idle out replaced; DNS over HTTPS with an IPv6 address or another port in the URI |
| [imap-codec](imap-codec) 2.0.0-alpha.10 | Gmail FETCH items; OBJECTID's EMAILID, THREADID and STATUS MAILBOXID; PREVIEW and SAVEDATE; FETCH ANNOTATION; STATUS APPENDLIMIT; LIST-EXTENDED data after the name; UIDONLY's UIDFETCH; BINARY's origin; bounded lists; a large message's room is let go of; dates without chrono |
| [imap-next](imap-next) 0.3.4 | Commands encoded by the caller; a literal refused with NO ends its command; each response's bytes as received |
| [imap-types](imap-types) 2.0.0-alpha.8 | The types for imap-codec's patches: Gmail FETCH items, object ids, PREVIEW, SAVEDATE, ANNOTATION, STATUS APPENDLIMIT, BINARY's origin; dates without chrono |
| [krilla](krilla) 0.8.2 | An embedded font's subset tag tells fonts of one name and one set of glyphs apart |
| [mail-auth](mail-auth) 0.17.7 | Authentication-Results entries for methods the crate doesn't build (Picacho Server's `bimi`), also in ARC seals |
| [markdown](markdown) 1.0.0 | Parsing takes time in proportion to a paragraph's lines, not to their square; definitions and footnotes are found by name |
| [native-tls](native-tls) 0.2.18 | The negotiated TLS version and cipher suite (`negotiated_protocol`, `negotiated_cipher`); the peer's certificate chain; Encrypted ClientHello with OpenSSL 4 (RFC 9849); the tls-exporter channel binding (RFC 9266) |
| [outlook-pst](outlook-pst) 1.2.0 | Limits on what reading a PST file takes, so that hostile ones end in an error and damaged ones don't panic; GUID lists, stale heap free counts and messages without sub-nodes read |
| [parley](parley) 0.14.0 | A line holding a very long grapheme is no longer walked once for each of its clusters; more styles than it numbers no longer panic |
| [parley_engine](parley_engine) 0.14.0 | A very long joined or kerned word is no longer shaped again for each of its lines |
| [pgp](pgp) 0.23.1 | Curve25519 secrets with leading zeros; Ed25519 keys from GnuPG whose secret starts with zeros; LibrePGP, GnuPG's OpenPGP: version 5 keys and signatures, Kyber, and messages to them; DSA keys with a short generator no longer panic |
| [reqwest](reqwest) 0.13.5 | The negotiated TLS version and cipher suite in `TlsInfo` with native-tls; Extended CONNECT (RFC 8441) and blocking upgrades; connector layers can connect again; HTTP/3 with TLS settings for each connection, used where the client's owner chooses, also through SOCKS5 proxies (a reset one ends the connection) |
| [resvg](resvg) 0.51.0 | Drawing an SVG is charged to a budget |
| [schannel](schannel) 0.1.31 | The negotiated protocol and cipher suite, for native-tls |
| [simplecss](simplecss) 0.2.2 | Parsing takes time in proportion to the text; selectors and declaration copies bounded |
| [stylo_derive](stylo_derive) 0.26.0 | ToCss explicit error type |
| [svgtypes](svgtypes) 0.16.2 | A path's arc is cut into a bounded number of curves |
| [tiny-skia](tiny-skia) 0.12.0 | A limit on how far filling a path may go; spans held to their row |
| [usvg](usvg) 0.51.0 | A budget for what reading and drawing an SVG take; a font fallback that reads each face once |
| [wasm_thread](wasm_thread) 0.3.3 | No `eval` (strict content security policies); threads get the stack asked for, and a finished one's stack and TLS are freed |
| [webauthn-authenticator-rs](webauthn-authenticator-rs) 0.6.3 | The `hmac-secret` extension on makeCredential and getAssertion, also through Windows' WebAuthn API; cancellable Windows Hello operations |

Each folder has the crate (`crate/`), its patches, its license and a README.
A folder with an `UPSTREAM` file takes its crate from a Git commit rather
than a crates.io release.

All rights to this software belong to its original authors. Each crate keeps
its upstream license, found in its folder; the patches are offered under the
same license.
