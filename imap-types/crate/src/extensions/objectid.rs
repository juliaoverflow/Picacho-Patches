//! IMAP Extension for Object Identifiers (RFC 8474): EMAILID and THREADID
//! in FETCH, MAILBOXID in STATUS.

use alloc::string::String;
use core::fmt::{Display, Formatter};

use bounded_static_derive::ToStatic;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::error::{ValidationError, ValidationErrorKind};

/// An object id: 1 to 255 letters, digits, `-` and `_` (RFC 8474 §4).
///
/// ```abnf
/// objectid = 1*255(ALPHA / DIGIT / "_" / "-")
/// ```
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "String"))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, ToStatic)]
pub struct ObjectId(String);

impl ObjectId {
    /// The longest an object id may be.
    pub const MAX_LEN: usize = 255;

    /// Checks `value` is an object id.
    pub fn validate(value: impl AsRef<[u8]>) -> Result<(), ValidationError> {
        let value = value.as_ref();
        if value.is_empty() {
            return Err(ValidationError::new(ValidationErrorKind::Empty));
        }
        if value.len() > Self::MAX_LEN {
            return Err(ValidationError::new(ValidationErrorKind::Invalid));
        }
        if let Some(at) = value.iter().position(|b| !is_objectid_char(*b)) {
            return Err(ValidationError::new(ValidationErrorKind::InvalidByteAt {
                byte: value[at],
                at,
            }));
        }
        Ok(())
    }

    /// The id.
    pub fn inner(&self) -> &str {
        &self.0
    }
}

/// `ALPHA / DIGIT / "_" / "-"`
pub fn is_objectid_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

impl TryFrom<&str> for ObjectId {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::validate(value)?;
        Ok(Self(value.into()))
    }
}

impl TryFrom<String> for ObjectId {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::validate(&value)?;
        Ok(Self(value))
    }
}

impl AsRef<str> for ObjectId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Display for ObjectId {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_objectid_validation() {
        assert!(ObjectId::try_from("F2212ea87-6097-4256-9d51-71338625").is_ok());
        assert!(ObjectId::try_from("M_1").is_ok());
        assert!(ObjectId::try_from("").is_err());
        assert!(ObjectId::try_from("a b").is_err());
        assert!(ObjectId::try_from("a".repeat(255).as_str()).is_ok());
        assert!(ObjectId::try_from("a".repeat(256).as_str()).is_err());
    }
}
