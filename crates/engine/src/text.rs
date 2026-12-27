//! Encoding detection and conversion to UTF-8.
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    /// Byte order mark, then UTF-8, then UTF-16 patterns, then Windows-1254.
    #[default]
    Auto,
    Utf8,
    Utf16Le,
    Utf16Be,
    /// Western European. Superset of ISO 8859-1 for printable text.
    Windows1252,
    /// Turkish. Differs from 1252 in six letters.
    Windows1254,
}

/// 0x80 to 0x9f of both single-byte encodings.
const HIGH: [u16; 32] = [
    0x20ac, 0xfffd, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039,
    0x0152, 0xfffd, 0x017d, 0xfffd, 0xfffd, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
    0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0xfffd, 0x017e, 0x0178,
];
fn single(b: u8, turkish: bool) -> char {
    match b {
        0x80..=0x9f => char::from_u32(HIGH[b as usize - 0x80].into()).unwrap(),
        0xd0 if turkish => 'Ğ',
        0xdd if turkish => 'İ',
        0xde if turkish => 'Ş',
        0xf0 if turkish => 'ğ',
        0xfd if turkish => 'ı',
        0xfe if turkish => 'ş',
        _ => b.into(),
    }
}

/// Decide from the first bytes of a file. `None` means binary content.
/// The second value is the length of a byte order mark.
pub fn detect(head: &[u8], complete: bool) -> Option<(Encoding, usize)> {
    if head.starts_with(&[0xef, 0xbb, 0xbf]) {
        return Some((Encoding::Utf8, 3));
    }
    if head.starts_with(&[0xff, 0xfe]) {
        return Some((Encoding::Utf16Le, 2));
    }
    if head.starts_with(&[0xfe, 0xff]) {
        return Some((Encoding::Utf16Be, 2));
    }
    let sample = &head[..head.len().min(8192)];
    let zeros = memchr::memchr_iter(0, sample).count();
    if zeros > 0 {
        // Latin text in UTF-16 has a zero in nearly every second byte.
        let odd = sample
            .iter()
            .skip(1)
            .step_by(2)
            .filter(|&&b| b == 0)
            .count();
        let even = zeros - odd;
        let half = sample.len() / 2;
        return if odd * 10 > half * 7 && even * 20 < half {
            Some((Encoding::Utf16Le, 0))
        } else if even * 10 > half * 7 && odd * 20 < half {
            Some((Encoding::Utf16Be, 0))
        } else {
            None
        };
    }
    Some(match std::str::from_utf8(head) {
        Ok(_) => (Encoding::Utf8, 0),
        // A sequence cut off by the end of the sample is fine.
        Err(e) if e.error_len().is_none() && !complete => (Encoding::Utf8, 0),
        Err(_) => (Encoding::Windows1254, 0),
    })
}

/// Incremental conversion. Incomplete sequences wait for the next call.
pub struct Decoder {
    encoding: Encoding,
    rest: Vec<u8>,
}
impl Decoder {
    pub fn new(encoding: Encoding) -> Self {
        Self {
            encoding,
            rest: Vec::new(),
        }
    }
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        let mut utf8 = [0; 4];
        let mut put = |c: char| out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
        match self.encoding {
            Encoding::Auto | Encoding::Utf8 => out.extend_from_slice(bytes),
            Encoding::Windows1252 => bytes.iter().for_each(|&b| put(single(b, false))),
            Encoding::Windows1254 => bytes.iter().for_each(|&b| put(single(b, true))),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let joined: Cow<[u8]> = if self.rest.is_empty() {
                    bytes.into()
                } else {
                    let mut v = std::mem::take(&mut self.rest);
                    v.extend_from_slice(bytes);
                    v.into()
                };
                let big = self.encoding == Encoding::Utf16Be;
                let unit = |c: &[u8; 2]| {
                    if big {
                        u16::from_be_bytes(*c)
                    } else {
                        u16::from_le_bytes(*c)
                    }
                };
                let mut n = joined.len() / 2 * 2;
                // Keep a trailing high surrogate together with its partner.
                if n >= 2 && (0xd800..0xdc00).contains(&unit(&[joined[n - 2], joined[n - 1]])) {
                    n -= 2;
                }
                char::decode_utf16(joined[..n].as_chunks().0.iter().map(unit))
                    .for_each(|c| put(c.unwrap_or(char::REPLACEMENT_CHARACTER)));
                self.rest = joined[n..].to_vec();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_common_encodings() {
        let utf16: Vec<u8> = "satır 1\r\nsatır 2"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let utf16be: Vec<u8> = utf16.chunks(2).flat_map(|c| [c[1], c[0]]).collect();
        for (bytes, expected) in [
            (&b"plain"[..], Some((Encoding::Utf8, 0))),
            (b"\xef\xbb\xbfbom", Some((Encoding::Utf8, 3))),
            ("ığüşöç".as_bytes(), Some((Encoding::Utf8, 0))),
            (b"\xfe\xfd\xf0", Some((Encoding::Windows1254, 0))),
            (&utf16, Some((Encoding::Utf16Le, 0))),
            (&utf16be, Some((Encoding::Utf16Be, 0))),
            (b"MZ\0\0\x03\0\0\0\x04\0", None),
        ] {
            assert_eq!(detect(bytes, true), expected);
        }
        assert_eq!(
            detect(&"ş".as_bytes()[..1], false),
            Some((Encoding::Utf8, 0))
        );
    }
    #[test]
    fn split_points_do_not_matter() {
        let s = "a😀ığ\n";
        for big in [false, true] {
            let bytes: Vec<u8> = s
                .encode_utf16()
                .flat_map(|u| {
                    if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    }
                })
                .collect();
            for cut in 0..bytes.len() {
                let mut d = Decoder::new(if big {
                    Encoding::Utf16Be
                } else {
                    Encoding::Utf16Le
                });
                let mut out = Vec::new();
                d.push(&bytes[..cut], &mut out);
                d.push(&bytes[cut..], &mut out);
                assert_eq!(out, s.as_bytes());
            }
        }
        let mut out = Vec::new();
        Decoder::new(Encoding::Windows1254).push(b"\xddstanbul \x80", &mut out);
        assert_eq!(out, "İstanbul €".as_bytes());
    }
}
