//!
//! https://tools.ietf.org/html/rfc5464
//!
//! IMAP METADATA extension
//!

// rustfmt doesn't do a very good job on nom parser invocations.
#![cfg_attr(rustfmt, rustfmt_skip)]

use nom::IResult;

use crate::core::*;
use crate::types::*;
use std::str;

fn is_entry_component_char(c: u8) -> bool {
    c < 0x80 && c > 0x19 && c != b'*' && c != b'%' && c != b'/'
}

// An entry name (RFC 5464 §3.2): `/private` or `/shared`, then one or more
// `/`-separated components of entry-component characters (no empty
// component, so no `//` and no trailing `/`). Upstream took only the
// entries RFC 5464 itself names (`/shared/admin`, `…/comment`,
// `…/vendor/…`) and failed the whole command on others, such as
// IMAPSIEVE's `/shared/imapsieve/script` (RFC 6785 §3.1) or FILTERS'
// `/private/filters/values/…` (RFC 5466 §3.1); Picacho patch 0010 takes
// any well-formed path. The scope is matched without regard to case.
fn valid_entry_name(name: &[u8]) -> bool {
    let scoped = |scope: &[u8]| {
        name.len() > scope.len()
            && name[..scope.len()].eq_ignore_ascii_case(scope)
            && name[scope.len()] == b'/'
    };
    let path = if scoped(b"/private") {
        &name[8..]
    } else if scoped(b"/shared") {
        &name[7..]
    } else {
        return false;
    };
    // `path` starts with '/': each component follows one.
    path[1..]
        .split(|c| *c == b'/')
        .all(|component| !component.is_empty() && component.iter().all(|c| is_entry_component_char(*c)))
}

fn entry_name(i: &[u8]) -> IResult<&[u8], &[u8]> {
    let (rest, name) = astring(i)?;
    if valid_entry_name(name) {
        Ok((rest, name))
    } else {
        Err(nom::Err::Error((i, nom::error::ErrorKind::Verify)))
    }
}

// Entry names are 7-bit (`valid_entry_name`), so always UTF-8.
fn slice_to_str(i: &[u8]) -> &str {
    str::from_utf8(i).unwrap_or_default()
}

// A quoted string's contents with its escapes (`\"`, `\\`) undone.
fn unescape(quoted: &[u8]) -> Vec<u8> {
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
    out
}

named!(nil_value<Option<String>>, do_parse!(
    tag_no_case!("NIL") >>
        (None)
));

// A value: a quoted string, its escapes undone, or a literal (RFC 5464
// §4.4: `value = nstring / literal8`), literal8's `~{n}` too. Values are
// meant to be UTF-8; others are kept with their bad bytes replaced
// (Picacho patch 0010), where upstream panicked.
named!(string_value<Option<String>>, do_parse!(
    value: alt!(
        map!(quoted, unescape) |
        map!(preceded!(opt!(tag!("~")), literal), <[u8]>::to_vec)
    ) >>
        (Some(match String::from_utf8(value) {
            Ok(text) => text,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }))
));

named!(keyval_list<Vec<Metadata>>, do_parse!(
    list: parenthesized_nonempty_list!(do_parse!(
        key: map!(entry_name, slice_to_str) >>
            tag!(" ") >>
            value: alt!(nil_value | string_value) >>
            (Metadata{entry: key.to_string(), value})
    )) >>
        (list)
));

named!(entry_list<Vec<&str>>, do_parse!(
    list: separated_list!(tag!(" "), map!(entry_name, slice_to_str)) >>
        (list)
));

// The mailbox is an astring (RFC 5464 §4.4.1: `mailbox`); upstream took
// only a quoted string, so an atom or a literal (and, unchecked, a name
// that isn't UTF-8) failed. Picacho patch 0010.
named!(metadata_common<&str>, do_parse!(
    tag_no_case!("METADATA ") >>
        mbox: astring_utf8 >>
        tag!(" ") >>
        (if mbox.eq_ignore_ascii_case("INBOX") { "INBOX" } else { mbox })
));

// [RFC5464 - 4.4.1 METADATA Response with values]
named!(metadata_solicited<Response>, do_parse!(
    mbox: metadata_common >>
    tail: keyval_list >>
        (Response::MailboxData(MailboxDatum::MetadataSolicited {
            mailbox: mbox, values: tail
        }))
));

// [RFC5464 - 4.4.2 Unsolicited METADATA Response without values]
named!(metadata_unsolicited<Response>, do_parse!(
    mbox: metadata_common >>
        tail: entry_list >>
        (Response::MailboxData(MailboxDatum::MetadataUnsolicited {
            mailbox: mbox, values: tail
        }))
));

// Parse solicited or unsolicited METADATA response.
named!(pub resp_metadata<Response>, do_parse!(
    r: alt!(metadata_solicited |
            metadata_unsolicited) >>
        (r)
));

#[cfg(test)]
mod tests {
    use super::{metadata_solicited, metadata_unsolicited};
    use crate::types::*;

    #[test]
    fn test_solicited_fail_1() {
        match metadata_solicited(b"METADATA \"\" (/asdfg \"asdf\")\r\n") {
            Err(_) => {}
            _ => panic!("Error required when entry name is not starting with /private or /shared"),
        }
    }

    #[test]
    fn test_solicited_fail_malformed_entries() {
        for entry in [
            &b"/shared"[..],
            b"/private/",
            b"/shared//comment",
            b"/shared/comment/",
            b"/shared/com*ment",
            b"/private/a%b",
            b"/sharedx/comment",
            b"/public/comment",
            b"\"/shared/caf\xc3\xa9\"",
        ] {
            let mut line = b"METADATA \"\" (".to_vec();
            line.extend_from_slice(entry);
            line.extend_from_slice(b" \"asdf\")\r\n");
            if let Ok(r) = metadata_solicited(&line) {
                panic!("entry {:?} should be refused: {:?}", String::from_utf8_lossy(entry), r);
            }
        }
    }

    // Entries other RFCs define, and any well-formed path, are taken
    // (Picacho patch 0010); so are an atom or a literal for the mailbox.
    #[test]
    fn test_solicited_other_entries() {
        match metadata_solicited(
            b"METADATA INBOX (/shared/imapsieve/script \"filter\" \
              /private/filters/values/inv NIL /Shared/Admin {3}\r\na\"b \
              /private/comment \"say \\\"hi\\\" \\\\o/\" /private/vendor/x ~{2}\r\n\xff!)\r\n",
        ) {
            Ok((i, Response::MailboxData(MailboxDatum::MetadataSolicited { mailbox, values }))) => {
                assert_eq!(i, b"\r\n");
                assert_eq!(mailbox, "INBOX");
                let got: Vec<(&str, Option<&str>)> =
                    values.iter().map(|m| (m.entry.as_str(), m.value.as_deref())).collect();
                assert_eq!(got, [
                    ("/shared/imapsieve/script", Some("filter")),
                    ("/private/filters/values/inv", None),
                    ("/Shared/Admin", Some("a\"b")),
                    ("/private/comment", Some("say \"hi\" \\o/")),
                    ("/private/vendor/x", Some("\u{fffd}!")),
                ]);
            }
            rsp => panic!("unexpected response {:?}", rsp),
        }
        match metadata_unsolicited(b"METADATA {5}\r\nWork. /shared/imapsieve/script\r\n") {
            Ok((i, Response::MailboxData(MailboxDatum::MetadataUnsolicited { mailbox, values }))) => {
                assert_eq!(i, b"\r\n");
                assert_eq!(mailbox, "Work.");
                assert_eq!(values, ["/shared/imapsieve/script"]);
            }
            rsp => panic!("unexpected response {:?}", rsp),
        }
        // A mailbox name that isn't UTF-8 is refused, not a panic.
        assert!(metadata_solicited(b"METADATA \"\xff\" (/shared/comment NIL)\r\n").is_err());
    }

    #[test]
    fn test_solicited_success() {
        match metadata_solicited(
            b"METADATA \"mbox\" (/shared/vendor/vendorname \"asdf\" \
              /private/comment/a \"bbb\")\r\n",
        ) {
            Ok((i, Response::MailboxData(MailboxDatum::MetadataSolicited { mailbox, values }))) => {
                assert_eq!(mailbox, "mbox");
                assert_eq!(i, b"\r\n");
                assert_eq!(values.len(), 2);
                assert_eq!(values[0].entry, "/shared/vendor/vendorname");
                assert_eq!(
                    values[0]
                        .value
                        .as_ref()
                        .expect("None value is not expected"),
                    "asdf"
                );
                assert_eq!(values[1].entry, "/private/comment/a");
                assert_eq!(
                    values[1]
                        .value
                        .as_ref()
                        .expect("None value is not expected"),
                    "bbb"
                );
            }
            _ => panic!("Correct METADATA response is not parsed properly."),
        }
    }

    #[test]
    fn test_literal_success() {
        // match metadata_solicited(b"METADATA \"\" (/shared/vendor/vendor.coi/a \"AAA\")\r\n")
        match metadata_solicited(b"METADATA \"\" (/shared/vendor/vendor.coi/a {3}\r\nAAA)\r\n") {
            Ok((i, Response::MailboxData(MailboxDatum::MetadataSolicited { mailbox, values }))) => {
                assert_eq!(mailbox, "");
                assert_eq!(i, b"\r\n");
                assert_eq!(values.len(), 1);
                assert_eq!(values[0].entry, "/shared/vendor/vendor.coi/a");
                assert_eq!(
                    values[0]
                        .value
                        .as_ref()
                        .expect("None value is not expected"),
                    "AAA"
                );
            }
            Err(e) => panic!("ERR: {:?}", e),
            _ => panic!("Strange failure"),
        }
    }

    #[test]
    fn test_unsolicited_success() {
        match metadata_unsolicited(b"METADATA \"theBox\" /shared/admin/qwe /private/comment/a\r\n")
        {
            Ok((
                i,
                Response::MailboxData(MailboxDatum::MetadataUnsolicited { mailbox, values }),
            )) => {
                assert_eq!(i, b"\r\n");
                assert_eq!(mailbox, "theBox");
                assert_eq!(values.len(), 2);
                assert_eq!(values[0], "/shared/admin/qwe");
                assert_eq!(values[1], "/private/comment/a");
            }
            _ => panic!("Correct METADATA response is not parsed properly."),
        }
    }
}
