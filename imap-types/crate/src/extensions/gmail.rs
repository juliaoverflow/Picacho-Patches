//! Gmail's IMAP extensions (X-GM-EXT-1): permanent message and thread ids,
//! and labels.
//!
//! See <https://developers.google.com/gmail/imap/imap-extensions>.

#[cfg(feature = "arbitrary")]
use arbitrary::Arbitrary;
use bounded_static_derive::ToStatic;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::core::{AString, Atom};

/// A label in an `X-GM-LABELS` list.
#[cfg_attr(feature = "arbitrary", derive(Arbitrary))]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "type", content = "content"))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, ToStatic)]
pub enum GmailLabel<'a> {
    /// One of Gmail's own labels, written as a flag: `\Inbox`, `\Sent`…
    /// (the atom without its backslash).
    System(Atom<'a>),
    /// A label of the user's (in modified UTF-7, or UTF-8 once UTF8=ACCEPT
    /// is enabled).
    Label(AString<'a>),
}
