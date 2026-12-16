//! IMAP Extension for Object Identifiers (RFC 8474).

use alloc::string::ToString;
use core::{fmt, str::from_utf8};

use imap_types::{
    extensions::objectid::{ObjectId, is_objectid_char},
    fetch::MessageDataItem,
    status::StatusDataItem,
};
use nom::{
    branch::alt,
    bytes::streaming::{tag_no_case, take_while_m_n},
    character::streaming::char,
    combinator::{map, value},
    sequence::{delimited, preceded},
};

use crate::{
    core::nil,
    decode::IMAPResult,
    encode::{EncodeContext, EncodeIntoContext},
};

/// ```abnf
/// objectid = 1*255(ALPHA / DIGIT / "_" / "-")
/// ```
pub(crate) fn objectid(input: &[u8]) -> IMAPResult<&[u8], ObjectId> {
    map(
        take_while_m_n(1, ObjectId::MAX_LEN, is_objectid_char),
        |bytes: &[u8]| {
            // # Safety
            //
            // `unwrap` is safe: `is_objectid_char` only takes ASCII, and
            // validation only checks the same characters and length.
            ObjectId::try_from(from_utf8(bytes).unwrap().to_string()).unwrap()
        },
    )(input)
}

/// ```abnf
/// fetch-emailid-resp  = "EMAILID" SP "(" objectid ")"
/// fetch-threadid-resp = "THREADID" SP ( "(" objectid ")" / nil )
/// ```
pub(crate) fn objectid_msg_att(input: &[u8]) -> IMAPResult<&[u8], MessageDataItem> {
    alt((
        map(
            preceded(
                tag_no_case(b"EMAILID "),
                delimited(char('('), objectid, char(')')),
            ),
            MessageDataItem::EmailId,
        ),
        map(
            preceded(
                tag_no_case(b"THREADID "),
                alt((
                    map(delimited(char('('), objectid, char(')')), Some),
                    value(None, nil),
                )),
            ),
            MessageDataItem::ThreadId,
        ),
    ))(input)
}

/// ```abnf
/// status-att-val =/ "MAILBOXID" SP "(" objectid ")"
/// ```
pub(crate) fn objectid_status_att_val(input: &[u8]) -> IMAPResult<&[u8], StatusDataItem> {
    map(
        preceded(
            tag_no_case(b"MAILBOXID "),
            delimited(char('('), objectid, char(')')),
        ),
        StatusDataItem::MailboxId,
    )(input)
}

impl EncodeIntoContext for ObjectId {
    fn encode_ctx(&self, ctx: &mut EncodeContext) -> fmt::Result {
        ctx.write_all(self.inner().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use core::num::NonZeroU32;

    use imap_types::{
        core::Vec1,
        mailbox::Mailbox,
        response::{Data, Response},
    };

    use super::*;
    use crate::testing::kat_inverse_response;

    #[test]
    fn test_kat_inverse_objectid() {
        kat_inverse_response(&[
            (
                b"* 3 FETCH (UID 7 EMAILID (M6d99ac3275bb4e) THREADID (T64b478a75b7ea9))\r\n"
                    .as_ref(),
                b"".as_ref(),
                Response::Data(Data::Fetch {
                    seq: NonZeroU32::new(3).unwrap(),
                    items: Vec1::try_from(vec![
                        MessageDataItem::Uid(NonZeroU32::new(7).unwrap()),
                        MessageDataItem::EmailId(ObjectId::try_from("M6d99ac3275bb4e").unwrap()),
                        MessageDataItem::ThreadId(Some(
                            ObjectId::try_from("T64b478a75b7ea9").unwrap(),
                        )),
                    ])
                    .unwrap(),
                }),
            ),
            (
                b"* 3 FETCH (THREADID NIL)\r\n".as_ref(),
                b"".as_ref(),
                Response::Data(Data::Fetch {
                    seq: NonZeroU32::new(3).unwrap(),
                    items: Vec1::from(MessageDataItem::ThreadId(None)),
                }),
            ),
            (
                b"* STATUS INBOX (MESSAGES 1 MAILBOXID (F2212ea87-6097-4256-9d51-71338625))\r\n"
                    .as_ref(),
                b"".as_ref(),
                Response::Data(Data::Status {
                    mailbox: Mailbox::Inbox,
                    items: vec![
                        StatusDataItem::Messages(1),
                        StatusDataItem::MailboxId(
                            ObjectId::try_from("F2212ea87-6097-4256-9d51-71338625").unwrap(),
                        ),
                    ]
                    .into(),
                }),
            ),
        ]);
    }

    #[test]
    fn test_objectid_too_long() {
        let long = alloc::format!("EMAILID ({})", "a".repeat(256));
        assert!(objectid_msg_att(long.as_bytes()).is_err());
    }
}
