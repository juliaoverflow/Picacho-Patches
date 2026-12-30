//! Picacho patch: how much text a style sheet may write into one document.
//!
//! A `content` string or a `list-style-type` string is copied for each element
//! it applies to, and every copy is shaped letter by letter: so small
//! messages could take gigabytes.

/// The most letters a document holds that style sheets wrote into it.
const MOST_GENERATED_LETTERS: usize = 1_000_000;

/// The letters held now. What is replaced is given back first, so laying a
/// document out again doesn't use anything up.
#[derive(Default)]
pub(crate) struct GeneratedLetters(usize);

impl GeneratedLetters {
    /// The part of `text` there is room for, which is counted as held.
    pub(crate) fn take<'a>(&mut self, text: &'a str) -> &'a str {
        let room = MOST_GENERATED_LETTERS - self.0;
        let mut letters = 0;
        let end = text
            .char_indices()
            .inspect(|_| letters += 1)
            .nth(room)
            .map(|(at, _)| at);
        self.0 += letters.min(room);
        &text[..end.unwrap_or(text.len())]
    }

    pub(crate) fn give_back(&mut self, letters: usize) {
        self.0 = self.0.saturating_sub(letters);
    }
}
