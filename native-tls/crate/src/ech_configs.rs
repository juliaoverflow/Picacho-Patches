// Picacho patch 0003: which of an ECHConfigList's configurations a client may
// use (RFC 9849 sections 4, 4.2 and 6.1.7), before the TLS library is asked
// whether it knows their algorithms.

const VERSION: u16 = 0xfe0d;

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = rest;
        Some(taken)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn vec8(&mut self) -> Option<&'a [u8]> {
        let n = self.u8()?;
        self.take(n.into())
    }
    fn vec16(&mut self) -> Option<&'a [u8]> {
        let n = self.u16()?;
        self.take(n.into())
    }
}

struct Config<'a> {
    version: u16,
    contents: &'a [u8],
    /// The ECHConfig, its version and length included.
    whole: &'a [u8],
}

/// `list`'s configurations; none where the list isn't well formed.
fn configs(list: &[u8]) -> Option<Vec<Config<'_>>> {
    let mut outer = Reader(list);
    let mut rest = Reader(outer.vec16()?);
    if !outer.0.is_empty() || rest.0.len() < 4 {
        return None;
    }
    let mut found = Vec::new();
    while !rest.0.is_empty() {
        let whole = rest.0;
        let version = rest.u16()?;
        let contents = rest.vec16()?;
        found.push(Config {
            version,
            contents,
            whole: &whole[..4 + contents.len()],
        });
    }
    Some(found)
}

pub fn well_formed(list: &[u8]) -> bool {
    configs(list).is_some()
}

/// The configurations of `list` a client may use, each as a list of its own,
/// in the server's order.
pub fn suitable(list: &[u8]) -> Vec<Vec<u8>> {
    configs(list)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.version == VERSION && usable(c.contents).unwrap_or(false))
        .filter_map(|c| {
            let len = u16::try_from(c.whole.len()).ok()?;
            Some([&len.to_be_bytes(), c.whole].concat())
        })
        .collect()
}

fn usable(contents: &[u8]) -> Option<bool> {
    let mut r = Reader(contents);
    let _config_id = r.u8()?;
    let kem = r.u16()?;
    let key = r.vec16()?;
    let suites = r.vec16()?;
    let _maximum_name_length = r.u8()?;
    let name = r.vec8()?;
    let mut extensions = Reader(r.vec16()?);
    if !r.0.is_empty() || suites.len() < 4 || suites.len() % 4 != 0 || !public_key_fits(kem, key) {
        return Some(false);
    }
    let mut seen = Vec::new();
    while !extensions.0.is_empty() {
        let kind = extensions.u16()?;
        extensions.vec16()?;
        // None is known here, so one marked mandatory (the high bit) rules
        // the configuration out.
        if kind & 0x8000 != 0 || seen.contains(&kind) {
            return Some(false);
        }
        seen.push(kind);
    }
    Some(std::str::from_utf8(name).is_ok_and(valid_public_name))
}

/// A key of the wrong length for its KEM (RFC 9180 section 7.1) would fail the
/// connection once chosen rather than be passed over. Other KEMs are left to
/// the TLS library.
fn public_key_fits(kem: u16, key: &[u8]) -> bool {
    match kem {
        0x0010 => key.len() == 65,
        0x0011 => key.len() == 97,
        0x0012 => key.len() == 133,
        0x0020 => key.len() == 32,
        0x0021 => key.len() == 56,
        _ => !key.is_empty(),
    }
}

/// RFC 9849 section 6.1.7: LDH labels, the last not one that could be read as
/// part of an IPv4 address.
fn valid_public_name(name: &str) -> bool {
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let last = name.rsplit('.').next().unwrap_or_default();
    let hex = last
        .strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()));
    name.len() <= 253
        && name.split('.').all(label)
        && !last.bytes().all(|b| b.is_ascii_digit())
        && !hex
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(version: u16, kem: u16, key: usize, name: &str, extensions: &[u8]) -> Vec<u8> {
        let mut c = vec![7];
        c.extend(kem.to_be_bytes());
        c.extend((key as u16).to_be_bytes());
        c.extend(vec![9; key]);
        c.extend([0, 4, 0, 1, 0, 1, 0, name.len() as u8]);
        c.extend(name.as_bytes());
        c.extend((extensions.len() as u16).to_be_bytes());
        c.extend(extensions);
        let mut out = version.to_be_bytes().to_vec();
        out.extend((c.len() as u16).to_be_bytes());
        out.extend(c);
        out
    }
    fn list(configs: &[Vec<u8>]) -> Vec<u8> {
        let all = configs.concat();
        [&(all.len() as u16).to_be_bytes()[..], &all].concat()
    }

    #[test]
    fn rfc_9848_example_is_suitable() {
        // RFC 9848 section 3, figure 1.
        let example = [
            0x00, 0x48, 0xfe, 0x0d, 0x00, 0x44, 0x01, 0x00, 0x20, 0x00, 0x20, 0x1d, 0x77, 0xeb,
            0x1c, 0x52, 0x2d, 0x08, 0x60, 0x5b, 0x17, 0x9d, 0x42, 0x14, 0xee, 0x4a, 0x36, 0x35,
            0xdf, 0x7e, 0x17, 0xc3, 0x36, 0xea, 0x90, 0x06, 0x65, 0x5a, 0x73, 0xfc, 0xaa, 0xd6,
            0x3e, 0x00, 0x04, 0x00, 0x01, 0x00, 0x01, 0x64, 0x15, 0x65, 0x63, 0x68, 0x2d, 0x73,
            0x69, 0x74, 0x65, 0x73, 0x2e, 0x65, 0x78, 0x61, 0x6d, 0x70, 0x6c, 0x65, 0x2e, 0x6e,
            0x65, 0x74, 0x00, 0x00,
        ];
        assert!(well_formed(&example));
        assert_eq!(suitable(&example), [example.to_vec()]);
    }

    #[test]
    fn unusable_configurations_are_passed_over() {
        let good = config(VERSION, 0x20, 32, "a.example", &[0x7a, 0x7a, 0, 1, 5]);
        let mixed = list(&[
            config(0xfe0c, 0x20, 32, "a.example", &[]),
            config(VERSION, 0x20, 31, "a.example", &[]),
            config(VERSION, 0x20, 32, "a.example", &[0xfa, 0xfa, 0, 0]),
            config(VERSION, 0x20, 32, "a.example", &[0, 1, 0, 0, 0, 1, 0, 0]),
            good.clone(),
        ]);
        assert!(well_formed(&mixed));
        assert_eq!(suitable(&mixed), [list(&[good])]);
    }

    #[test]
    fn malformed_lists_give_nothing() {
        let good = list(&[config(VERSION, 0x20, 32, "a.example", &[])]);
        for bad in [
            &[][..],
            &[0, 0],
            &good[..good.len() - 1],
            &[&good[..], &[0]].concat(),
        ] {
            assert!(!well_formed(bad));
            assert!(suitable(bad).is_empty());
        }
    }

    #[test]
    fn public_names_are_host_names_never_addresses() {
        for good in ["example", "a-b.example.net", "1.example", "0xg.0xyz"] {
            assert!(valid_public_name(good), "{good}");
        }
        for bad in [
            "",
            ".example",
            "example.",
            "a..b",
            "-a.example",
            "a_b.example",
            "192.0.2.1",
            "example.0x",
            "example.0X1f",
            "example.123",
        ] {
            assert!(!valid_public_name(bad), "{bad}");
        }
        assert!(!valid_public_name(&format!("{}.example", "a".repeat(64))));
    }
}
