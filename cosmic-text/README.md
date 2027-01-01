# cosmic-text

Upstream: [`cosmic-text`](https://crates.io/crates/cosmic-text) 0.19.0, from
[pop-os/cosmic-text](https://github.com/pop-os/cosmic-text).
License: MIT or Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Copyright
belongs to System76 and the cosmic-text authors.

`crate/` is the crates.io release with `patches/` applied in order.

## Patches

### 0001 Linear font fallback

Taking over the glyphs of a fallback font was `Vec::contains`, `remove` and
`insert` for each glyph, quadratic in a word's length.
This is upstream's commit
[2b4c6bee](https://github.com/pop-os/cosmic-text/commit/2b4c6bee34d7636ff9253d4465aef6f377b6ba38)
("fix: non-quadratic font fallback", by Mim van den Bos), as it is.

Remove with the first release after 0.19.0.

### 0002 Characters are looked for only in faces that have them

While a word had a character no preset font has, every installed face was
shaped with it in turn, and again for the next word; each stayed mapped.
One mail with a few such characters froze the window for seconds.

Now the character maps say which faces have which characters
(`src/font/coverage.rs`). The faces beyond the preset families are held to
those that have a missing one, and where none has any, the search ends at
once. A cluster is only taken from a face that has all of it, so only faces
with all its characters (or all their canonical parts) are asked for; what
draws nothing, and white space, needn't be in them.

`FontSystem::prepare_fallback` reads the maps on a background thread; until
it is done only the preset families are tried, and shaping never waits.
Without the call they are read the first time such a character is shaped.
`db_mut` has the faces added since read the next time.
`FontSystem::poll_fallback` says, without waiting, when the read is done and
whether text shaped meanwhile lacks glyphs, so that it can be shaped again.
On Android, which had no preset families, Noto's are now preset: they are all
there is during the read.
Adds a dependency on `unicode-normalization`.

`cargo test --test missing_characters` and `cargo test --lib`.

Not yet offered upstream.

### 0003 A shape cache that can be left on

For the `shape-run-cache` feature, which GPUI's renderer turns on:

- The key has the text's direction: a bracket shaped from right to left is
  the mirrored glyph, and was reused from left to right.
- `db_mut` empties the cache, and a word with a missing glyph isn't kept
  while `prepare_fallback`'s thread is still reading.
- `ShapeRunCache::line_shaped`, called after each line, keeps it to the words
  of the last 16 KB or so of text; a longer line empties it.

`cargo test -q --features shape-run-cache --test shape_cache`.

Not yet offered upstream.

### 0004 The Ogham space and the non-breaking hyphen are found

Of white space only U+1680 is drawn, as a line, so a face has to have it.
U+2011 is drawn from U+2010 by the shaper, so faces that have that one alone
are asked for too.

`cargo test --lib`.

Not yet offered upstream.

### 0005 No Git LFS

The release's `.gitattributes` keeps its test pictures and fonts in Git LFS.
Here they are ordinary files, byte for byte.

### 0006 Text in separate letters finds fonts with whole characters

0002 asked only faces that have each character of a cluster, or the parts of
one. The shaper also goes the other way: it draws 한 from ᄒ + ᅡ + ᆫ, and が
from か + U+3099, with a face that has only the whole character. Fonts such as
Nanum Gothic and IBM Plex Sans KR have the syllables and none of the letters,
so Korean text as macOS writes file names became boxes. The cluster's
composed form (NFC) is now asked for too.

Tests in `tests/missing_characters.rs`, with `fonts/ComposedCJK.otf`: a few
glyphs of Noto Sans CJK (OFL, `fonts/ComposedCJK-LICENSE`), without the
letters they are of.

`cargo test -q --test missing_characters`.

Not yet offered upstream.

### 0007 fontdb 0.24

`fontdb` 0.24 carries its own copy of `ttf-parser`, so that the unmaintained
crate leaves the lock file, and is the version `usvg` 0.51 uses.

Remove when cosmic-text takes `fontdb` 0.24.
