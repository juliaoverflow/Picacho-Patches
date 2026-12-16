//! IMAP ANNOTATE Extension (RFC 5257): annotations in FETCH replies.

use alloc::vec::Vec;

#[cfg(feature = "arbitrary")]
use arbitrary::Arbitrary;
use bounded_static_derive::ToStatic;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::core::{AString, NString8};

/// One annotation entry in an `ANNOTATION` FETCH item.
///
/// ```abnf
/// entry-att = entry SP "(" att-value *(SP att-value) ")"
/// att-value = attrib SP value
/// ```
///
/// A server reporting a change names the entries alone, without values
/// (`values` is then empty).
#[cfg_attr(feature = "arbitrary", derive(Arbitrary))]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, ToStatic)]
pub struct AnnotationEntry<'a> {
    /// The entry's name (`/comment`, `/altsubject`…).
    pub entry: AString<'a>,
    /// Each attribute (`value.priv`, `value.shared`…) with its value.
    pub values: Vec<(AString<'a>, NString8<'a>)>,
}
