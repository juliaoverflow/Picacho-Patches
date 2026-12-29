//! Gmail's IMAP extensions (X-GM-EXT-1).

use core::fmt;

use abnf_core::streaming::sp;
use imap_types::{extensions::gmail::GmailLabel, fetch::MessageDataItem};
use nom::{
    branch::alt,
    bytes::streaming::tag_no_case,
    character::streaming::char,
    combinator::{map, opt},
    multi::separated_list1,
    sequence::{delimited, preceded},
};

use crate::{
    core::{astring, atom, number64},
    decode::IMAPResult,
    encode::{EncodeContext, EncodeIntoContext},
};

/// ```abnf
/// gmail-msg-att = "X-GM-MSGID" SP number64 /
///                 "X-GM-THRID" SP number64 /
///                 "X-GM-LABELS" SP "(" [gmail-label *(SP gmail-label)] ")"
/// ```
pub(crate) fn gmail_msg_att(input: &[u8]) -> IMAPResult<&[u8], MessageDataItem> {
    alt((
        map(
            preceded(tag_no_case(b"X-GM-MSGID "), number64),
            MessageDataItem::GmailMsgId,
        ),
        map(
            preceded(tag_no_case(b"X-GM-THRID "), number64),
            MessageDataItem::GmailThrId,
        ),
        map(
            preceded(
                tag_no_case(b"X-GM-LABELS "),
                delimited(
                    char('('),
                    opt(bounded_list1(MAX_NAMES, gmail_label)),
                    char(')'),
                ),
            ),
            |labels| MessageDataItem::GmailLabels(labels.unwrap_or_default()),
        ),
    ))(input)
}

/// ```abnf
/// gmail-label = "\" atom / astring
/// ```
pub(crate) fn gmail_label(input: &[u8]) -> IMAPResult<&[u8], GmailLabel> {
    alt((
        map(preceded(char('\\'), atom), GmailLabel::System),
        map(astring, GmailLabel::Label),
    ))(input)
}

impl EncodeIntoContext for GmailLabel<'_> {
    fn encode_ctx(&self, ctx: &mut EncodeContext) -> fmt::Result {
        match self {
            GmailLabel::System(atom) => {
                ctx.write_all(b"\\")?;
                atom.encode_ctx(ctx)
            }
            GmailLabel::Label(label) => label.encode_ctx(ctx),
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use core::num::NonZeroU32;

    use imap_types::{
        core::{AString, Atom, Vec1},
        response::{Data, Response},
    };

    use super::*;
    use crate::testing::kat_inverse_response;

    #[test]
    fn test_kat_inverse_gmail_fetch() {
        kat_inverse_response(&[(
            b"* 3 FETCH (X-GM-MSGID 1278455344230334865 X-GM-THRID 12 X-GM-LABELS (\\Inbox \"Tax \\\"24\\\"\" Caf&AOk-) UID 7)\r\n".as_ref(),
            b"".as_ref(),
            Response::Data(Data::Fetch {
                seq: NonZeroU32::new(3).unwrap(),
                items: Vec1::try_from(vec![
                    MessageDataItem::GmailMsgId(1278455344230334865),
                    MessageDataItem::GmailThrId(12),
                    MessageDataItem::GmailLabels(vec![
                        GmailLabel::System(Atom::try_from("Inbox").unwrap()),
                        GmailLabel::Label(AString::try_from("Tax \"24\"").unwrap()),
                        GmailLabel::Label(AString::try_from("Caf&AOk-").unwrap()),
                    ]),
                    MessageDataItem::Uid(NonZeroU32::new(7).unwrap()),
                ])
                .unwrap(),
            }),
        )]);
    }

    #[test]
    fn test_gmail_empty_labels() {
        let (rest, item) = gmail_msg_att(b"X-GM-LABELS ())").unwrap();
        assert_eq!(rest, b")");
        assert_eq!(item, MessageDataItem::GmailLabels(vec![]));
    }
}
