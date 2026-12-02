//! FETCH attributes and untagged data from IMAP extensions that upstream
//! 0.10 doesn't parse. Picacho patch 0004; not part of upstream.
//!
//! - Gmail's thread id, `X-GM-THRID` (X-GM-EXT-1).
//! - RFC 8474 (OBJECTID): `EMAILID (id)` and `THREADID (id)` / `THREADID NIL`,
//!   and STATUS's `MAILBOXID (id)` (Picacho patch 0012).
//! - RFC 8970 (PREVIEW): `PREVIEW "text"` / `PREVIEW NIL`.
//! - RFC 8514 (SAVEDATE): `SAVEDATE "date"` / `SAVEDATE NIL`.
//! - RFC 3516 (BINARY): `BINARY[1.2]<0> ~{n}` and `BINARY.SIZE[1.2] n`.
//! - RFC 5257 (ANNOTATE): a message's `ANNOTATION (entry (attrib value …) …)`,
//!   or `ANNOTATION (entry …)` naming entries that changed (Picacho patch
//!   0011).
//! - RFC 7162 (QRESYNC): an unsolicited `VANISHED uids` is reported as
//!   `Response::Expunge(0)` (0 is never a sequence number), which `imap`
//!   treats as unilateral data rather than the server leaving. The earlier
//!   form, `VANISHED (EARLIER) uids`, answers a command and is kept as text.

// rustfmt doesn't do a very good job on nom parser invocations.
#![cfg_attr(rustfmt, rustfmt_skip)]

use std::borrow::Cow;
use std::str;

use nom::IResult;

use crate::core::*;
use crate::body::section_part;
use crate::types::*;

named!(pub (crate) msg_att_gmail_thrid<AttributeValue>, do_parse!(
    tag_no_case!("X-GM-THRID ") >>
    num: number_64 >>
    (AttributeValue::GmailThrId(num))
));

// objectid = 1*255(ALPHA / DIGIT / "_" / "-")
fn objectid_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

named!(objectid<&str>, map_res!(take_while1!(objectid_char), str::from_utf8));

// STATUS's MAILBOXID (RFC 8474 §4.1, Picacho patch 0012):
//   status-att-val =/ "MAILBOXID" SP "(" objectid ")"
// The id is 1 to 255 objectid characters. Unlike `objectid` above, a longer
// run is refused as soon as its 256th character has arrived, rather than
// waited on (Incomplete) for as long as the server keeps sending.
fn mailbox_objectid(i: &[u8]) -> IResult<&[u8], &str> {
    const MAX: usize = 255;
    match i.iter().take(MAX + 1).position(|c| !objectid_char(*c)) {
        Some(0) => Err(nom::Err::Error((i, nom::error::ErrorKind::TakeWhile1))),
        Some(n) => match str::from_utf8(&i[..n]) {
            Ok(id) => Ok((&i[n..], id)),
            Err(_) => Err(nom::Err::Error((i, nom::error::ErrorKind::Char))),
        },
        None if i.len() > MAX => Err(nom::Err::Error((i, nom::error::ErrorKind::TooLarge))),
        None => Err(nom::Err::Incomplete(nom::Needed::Size(1))),
    }
}

named!(pub (crate) status_att_val_mailbox_id<StatusAttribute>, do_parse!(
    tag_no_case!("MAILBOXID ") >>
    id: paren_delimited!(mailbox_objectid) >>
    (StatusAttribute::MailboxId(id.to_owned()))
));

named!(pub (crate) msg_att_email_id<AttributeValue>, do_parse!(
    tag_no_case!("EMAILID ") >>
    id: paren_delimited!(objectid) >>
    (AttributeValue::EmailId(id))
));

named!(pub (crate) msg_att_thread_id<AttributeValue>, do_parse!(
    tag_no_case!("THREADID ") >>
    id: alt!(
        map!(nil, |_| None) |
        map!(paren_delimited!(objectid), |id| Some(id))
    ) >>
    (AttributeValue::ThreadId(id))
));

named!(pub (crate) msg_att_preview<AttributeValue>, do_parse!(
    tag_no_case!("PREVIEW ") >>
    // RFC 8970 drafts sent the algorithm first: `PREVIEW (FUZZY) "…"`.
    opt!(do_parse!(paren_delimited!(atom) >> tag!(" ") >> ())) >>
    text: nstring >>
    (AttributeValue::Preview(text))
));

named!(pub (crate) msg_att_save_date<AttributeValue>, do_parse!(
    tag_no_case!("SAVEDATE ") >>
    date: nstring_utf8 >>
    (AttributeValue::SaveDate(date))
));

// literal8 = "~{" number "}" CRLF *OCTET
named!(literal8<&[u8]>, do_parse!(
    opt!(tag!("~")) >>
    tag!("{") >>
    len: number >>
    tag!("}") >>
    tag!("\r\n") >>
    data: take!(len) >>
    (data)
));

named!(binary_section<Vec<u32>>, do_parse!(
    tag!("[") >>
    part: opt!(section_part) >>
    tag!("]") >>
    (part.unwrap_or_default())
));

named!(pub (crate) msg_att_binary<AttributeValue>, do_parse!(
    tag_no_case!("BINARY") >>
    section: binary_section >>
    index: opt!(do_parse!(
        tag!("<") >>
        num: number >>
        tag!(">") >>
        (num)
    )) >>
    tag!(" ") >>
    data: alt!(
        map!(nil, |_| None) |
        map!(literal8, |d| Some(d)) |
        map!(quoted, |d| Some(d))
    ) >>
    (AttributeValue::Binary { section, index, data })
));

named!(pub (crate) msg_att_binary_size<AttributeValue>, do_parse!(
    tag_no_case!("BINARY.SIZE") >>
    section: binary_section >>
    tag!(" ") >>
    size: number >>
    (AttributeValue::BinarySize { section, size })
));

// ----- ANNOTATE (RFC 5257 §4.4, Picacho patch 0011) -----
//
// msg-att-dynamic =/ "ANNOTATION" SP
//                    ( "(" entry-att *(SP entry-att) ")" /
//                      "(" entry *(SP entry) ")" )
// entry-att       = entry SP "(" att-value *(SP att-value) ")"
// att-value       = attrib SP value
// entry, attrib   = string        ; servers send entries as atoms too
// value           = nstring / literal8

// A quoted string's contents with its escapes (`\"`, `\\`) undone; borrowed
// where it has none.
fn unescaped(quoted: &[u8]) -> Cow<[u8]> {
    if !quoted.contains(&b'\\') {
        return Cow::Borrowed(quoted);
    }
    let mut out = Vec::with_capacity(quoted.len());
    let mut bytes = quoted.iter();
    while let Some(&b) = bytes.next() {
        if b == b'\\' {
            if let Some(&next) = bytes.next() {
                out.push(next);
            }
        } else {
            out.push(b);
        }
    }
    Cow::Owned(out)
}

named!(annotation_value<Option<Cow<[u8]>>>, alt!(
    map!(nil, |_| None) |
    map!(quoted, |q| Some(unescaped(q))) |
    map!(literal8, |d| Some(Cow::Borrowed(d)))
));

named!(annotation_att_value<(&str, Option<Cow<[u8]>>)>, do_parse!(
    attrib: astring_utf8 >>
    tag!(" ") >>
    value: annotation_value >>
    ((attrib, value))
));

named!(annotation_entry_att<AnnotationEntry>, do_parse!(
    entry: astring_utf8 >>
    tag!(" ") >>
    values: parenthesized_nonempty_list!(annotation_att_value) >>
    (AnnotationEntry { entry, values })
));

named!(annotation_entry<AnnotationEntry>, map!(
    astring_utf8,
    |entry| AnnotationEntry { entry, values: Vec::new() }
));

named!(pub (crate) msg_att_annotation<AttributeValue>, do_parse!(
    tag_no_case!("ANNOTATION ") >>
    entries: alt!(
        parenthesized_nonempty_list!(annotation_entry_att) |
        parenthesized_nonempty_list!(annotation_entry)
    ) >>
    (AttributeValue::Annotation(entries))
));

// An unsolicited VANISHED (no EARLIER): reported as an expunge of
// sequence number 0, which `imap` passes on as unilateral data.
named!(pub (crate) resp_vanished_now<Response>, do_parse!(
    tag_no_case!("VANISHED ") >>
    not!(tag!("(")) >>
    take_while1!(|c: u8| c.is_ascii_digit() || c == b':' || c == b',') >>
    (Response::Expunge(0))
));

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use crate::parser::parse_response;
    use crate::types::*;

    #[test]
    fn extension_fetch_attributes() {
        let data = b"* 1 FETCH (UID 4 X-GM-THRID 1266894439832287888 EMAILID (M6d99ac3275bb4e) THREADID (T64b478a75b7ea9) PREVIEW \"Hello there\" SAVEDATE \"17-Jul-2026 02:44:25 -0700\")\r\n";
        let (rest, response) = parse_response(data).unwrap();
        assert!(rest.is_empty());
        let Response::Fetch(_, attributes) = response else { panic!("not a fetch") };
        assert!(attributes.contains(&AttributeValue::GmailThrId(1266894439832287888)));
        assert!(attributes.contains(&AttributeValue::EmailId("M6d99ac3275bb4e")));
        assert!(attributes.contains(&AttributeValue::ThreadId(Some("T64b478a75b7ea9"))));
        assert!(attributes.contains(&AttributeValue::Preview(Some(b"Hello there"))));
        let data = b"* 2 FETCH (UID 5 THREADID NIL PREVIEW NIL BINARY[1.2] ~{3}\r\nabc BINARY.SIZE[2] 1024)\r\n";
        let (_, response) = parse_response(data).unwrap();
        let Response::Fetch(_, attributes) = response else { panic!("not a fetch") };
        assert!(attributes.contains(&AttributeValue::ThreadId(None)));
        assert!(attributes.contains(&AttributeValue::Binary { section: vec![1, 2], index: None, data: Some(b"abc") }));
        assert!(attributes.contains(&AttributeValue::BinarySize { section: vec![2], size: 1024 }));
    }

    #[test]
    fn status_mailbox_id() {
        let data = b"* STATUS \"Projects/2026\" (UIDVALIDITY 42 MAILBOXID (F2212ea87-6097_x) MESSAGES 3)\r\n";
        let (rest, response) = parse_response(data).unwrap();
        assert!(rest.is_empty());
        let Response::MailboxData(MailboxDatum::Status { mailbox, status }) = response else { panic!("not a status") };
        assert_eq!(mailbox, "Projects/2026");
        assert_eq!(status, [
            StatusAttribute::UidValidity(42),
            StatusAttribute::MailboxId("F2212ea87-6097_x".to_owned()),
            StatusAttribute::Messages(3),
        ]);
        // Case doesn't matter in the item's name.
        let (_, response) = parse_response(b"* STATUS INBOX (mailboxid (Ab-1))\r\n").unwrap();
        let Response::MailboxData(MailboxDatum::Status { status, .. }) = response else { panic!("not a status") };
        assert_eq!(status, [StatusAttribute::MailboxId("Ab-1".to_owned())]);
        // 255 characters is the most an id may have.
        let longest = "a".repeat(255);
        let data = format!("* STATUS INBOX (MAILBOXID ({longest}))\r\n");
        let (_, response) = parse_response(data.as_bytes()).unwrap();
        let Response::MailboxData(MailboxDatum::Status { status, .. }) = response else { panic!("not a status") };
        assert_eq!(status, [StatusAttribute::MailboxId(longest)]);
        // Longer, empty, or with other characters, it isn't one; a longer
        // one is refused without waiting for its end.
        let data = format!("* STATUS INBOX (MAILBOXID ({}", "a".repeat(256));
        assert!(matches!(parse_response(data.as_bytes()), Err(nom::Err::Error(_))));
        for bad in [
            &b"* STATUS INBOX (MAILBOXID ())\r\n"[..],
            b"* STATUS INBOX (MAILBOXID (a b))\r\n",
            b"* STATUS INBOX (MAILBOXID (a.b))\r\n",
            b"* STATUS INBOX (MAILBOXID F1)\r\n",
        ] {
            assert!(parse_response(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
        // Until the id's end has arrived, more is needed.
        assert!(matches!(
            parse_response(b"* STATUS INBOX (MAILBOXID (F22"),
            Err(nom::Err::Incomplete(_))
        ));
    }

    #[test]
    fn annotation_fetch_attribute() {
        let data = b"* 3 FETCH (UID 7 ANNOTATION (/comment (\"value.priv\" {9}\r\nCall\r\nBo! \"value.shared\" NIL) \"/altsubject\" (\"value.shared\" \"say \\\"hi\\\"\" \"value.priv\" ~{2}\r\n\xff\x00)) FLAGS (\\Seen))\r\n";
        let (rest, response) = parse_response(data).unwrap();
        assert!(rest.is_empty());
        let Response::Fetch(3, attributes) = response else { panic!("not a fetch") };
        assert_eq!(attributes, [
            AttributeValue::Uid(7),
            AttributeValue::Annotation(vec![
                AnnotationEntry {
                    entry: "/comment",
                    values: vec![
                        ("value.priv", Some(Cow::Borrowed(&b"Call\r\nBo!"[..]))),
                        ("value.shared", None),
                    ],
                },
                AnnotationEntry {
                    entry: "/altsubject",
                    values: vec![
                        ("value.shared", Some(Cow::Owned(b"say \"hi\"".to_vec()))),
                        ("value.priv", Some(Cow::Borrowed(&b"\xff\x00"[..]))),
                    ],
                },
            ]),
            AttributeValue::Flags(vec!["\\Seen"]),
        ]);
        // An unsolicited change names the entries only (RFC 5257 §4.4).
        let (_, response) = parse_response(b"* 4 FETCH (ANNOTATION (/comment /flags/important) UID 9)\r\n").unwrap();
        let Response::Fetch(4, attributes) = response else { panic!("not a fetch") };
        assert_eq!(attributes[0], AttributeValue::Annotation(vec![
            AnnotationEntry { entry: "/comment", values: vec![] },
            AnnotationEntry { entry: "/flags/important", values: vec![] },
        ]));
        // Until the literal has arrived, more is needed.
        assert!(matches!(
            parse_response(b"* 3 FETCH (ANNOTATION (/comment (\"value.priv\" {9}\r\nCa"),
            Err(nom::Err::Incomplete(_))
        ));
        // An empty list isn't an annotation.
        assert!(parse_response(b"* 3 FETCH (ANNOTATION ())\r\n").is_err());
    }

    #[test]
    fn extension_untagged_data() {
        for line in [
            &b"* ESEARCH (TAG \"a1\") UID ALL 1:5,9\r\n"[..],
            b"* SORT 4 2 9\r\n",
            b"* THREAD (2)(3 6 (4 23)(44 7 96))\r\n",
            b"* VANISHED (EARLIER) 41,43:116\r\n",
        ] {
            let (_, response) = parse_response(line).unwrap();
            assert!(matches!(response, Response::Other(_)), "{response:?}");
        }
        let (_, response) = parse_response(b"* VANISHED 405,407\r\n").unwrap();
        assert_eq!(response, Response::Expunge(0));
    }
}
