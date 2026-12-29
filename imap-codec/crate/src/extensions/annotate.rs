//! IMAP ANNOTATE Extension (RFC 5257).

use core::fmt;

use abnf_core::streaming::sp;
use imap_types::{
    core::{NString8, Vec1},
    extensions::annotate::AnnotationEntry,
    fetch::MessageDataItem,
};
use nom::{
    branch::alt,
    bytes::streaming::tag_no_case,
    character::streaming::char,
    combinator::{map, opt},
    sequence::{delimited, preceded, separated_pair, tuple},
};

use crate::{
    core::{astring, bounded_list1, nstring},
    decode::IMAPResult,
    encode::{EncodeContext, EncodeIntoContext, utils::join_serializable},
    extensions::binary::literal8,
};

/// The most entries of one message, and values of one entry.
const MAX_ENTRIES: usize = 1_000;
const MAX_ATTRIBUTES: usize = 100;

/// ```abnf
/// fetch-annotation-resp = "ANNOTATION" SP "(" entry-att *(SP entry-att) ")"
/// entry-att             = entry [SP "(" att-value *(SP att-value) ")"]
/// att-value             = attrib SP value
/// value                 = nstring / literal8
/// ```
///
/// An entry without values is the form a server reports a change in.
/// Entries and attributes are strings (RFC 5257 §7); atoms are taken too.
pub(crate) fn annotation_msg_att(input: &[u8]) -> IMAPResult<&[u8], MessageDataItem> {
    let value = alt((
        map(nstring, NString8::NString),
        map(literal8, NString8::Literal8),
    ));
    let att_value = separated_pair(astring, sp, value);
    let entry_att = map(
        tuple((
            astring,
            opt(preceded(
                sp,
                delimited(
                    char('('),
                    bounded_list1(MAX_ATTRIBUTES, att_value),
                    char(')'),
                ),
            )),
        )),
        |(entry, values)| AnnotationEntry {
            entry,
            values: values.unwrap_or_default(),
        },
    );

    map(
        preceded(
            tag_no_case(b"ANNOTATION "),
            delimited(char('('), bounded_list1(MAX_ENTRIES, entry_att), char(')')),
        ),
        |entries| MessageDataItem::Annotation(Vec1::unvalidated(entries)),
    )(input)
}

impl EncodeIntoContext for AnnotationEntry<'_> {
    fn encode_ctx(&self, ctx: &mut EncodeContext) -> fmt::Result {
        self.entry.encode_ctx(ctx)?;
        if self.values.is_empty() {
            return Ok(());
        }
        ctx.write_all(b" (")?;
        for (i, (attrib, value)) in self.values.iter().enumerate() {
            if i > 0 {
                ctx.write_all(b" ")?;
            }
            attrib.encode_ctx(ctx)?;
            ctx.write_all(b" ")?;
            value.encode_ctx(ctx)?;
        }
        ctx.write_all(b")")
    }
}

pub(crate) fn encode_annotation(
    entries: &Vec1<AnnotationEntry>,
    ctx: &mut EncodeContext,
) -> fmt::Result {
    ctx.write_all(b"ANNOTATION (")?;
    join_serializable(entries.as_ref(), b" ", ctx)?;
    ctx.write_all(b")")
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use core::num::NonZeroU32;

    use imap_types::{
        core::{AString, NString},
        response::{Data, Response},
    };

    use super::*;
    use crate::testing::kat_inverse_response;

    #[test]
    fn test_kat_inverse_annotation() {
        kat_inverse_response(&[
            (
                b"* 3 FETCH (UID 7 ANNOTATION (/comment (value.priv \"My comment\" value.shared NIL)))\r\n"
                    .as_ref(),
                b"".as_ref(),
                Response::Data(Data::Fetch {
                    seq: NonZeroU32::new(3).unwrap(),
                    items: Vec1::try_from(vec![
                        MessageDataItem::Uid(NonZeroU32::new(7).unwrap()),
                        MessageDataItem::Annotation(Vec1::from(AnnotationEntry {
                            entry: AString::try_from("/comment").unwrap(),
                            values: vec![
                                (
                                    AString::try_from("value.priv").unwrap(),
                                    NString8::NString(NString::try_from("My comment").unwrap()),
                                ),
                                (
                                    AString::try_from("value.shared").unwrap(),
                                    NString8::NString(NString(None)),
                                ),
                            ],
                        })),
                    ])
                    .unwrap(),
                }),
            ),
            (
                b"* 3 FETCH (ANNOTATION (/comment /altsubject))\r\n".as_ref(),
                b"".as_ref(),
                Response::Data(Data::Fetch {
                    seq: NonZeroU32::new(3).unwrap(),
                    items: Vec1::from(MessageDataItem::Annotation(
                        Vec1::try_from(vec![
                            AnnotationEntry {
                                entry: AString::try_from("/comment").unwrap(),
                                values: vec![],
                            },
                            AnnotationEntry {
                                entry: AString::try_from("/altsubject").unwrap(),
                                values: vec![],
                            },
                        ])
                        .unwrap(),
                    )),
                }),
            ),
        ]);
    }

    #[test]
    fn test_annotation_literals() {
        let (rest, item) = annotation_msg_att(
            b"ANNOTATION (\"/comment\" (\"value.priv\" {5}\r\nab\r\nc \"value.shared\" ~{2}\r\nxy)))",
        )
        .unwrap();
        assert_eq!(rest, b")");
        let MessageDataItem::Annotation(entries) = item else {
            panic!("not an annotation");
        };
        assert_eq!(entries.as_ref()[0].values.len(), 2);
    }
}
