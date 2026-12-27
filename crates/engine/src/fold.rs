//! Case folding shared by indexing, name search and content search.
//!
//! Dotted and dotless i in either case fold to `i`, so Turkish and English
//! names are found with either keyboard. Other characters use the Unicode
//! lowercase mapping.

pub fn fold_char(c: char, out: &mut String) {
    match c {
        'A'..='Z' => out.push(c.to_ascii_lowercase()),
        '\0'..='\x7f' => out.push(c),
        'İ' | 'ı' => out.push('i'),
        _ => out.extend(c.to_lowercase()),
    }
}
pub fn fold_into(s: &str, out: &mut String) {
    if s.is_ascii() {
        let start = out.len();
        out.push_str(s);
        out[start..].make_ascii_lowercase();
    } else {
        s.chars().for_each(|c| fold_char(c, out));
    }
}
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    fold_into(s, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turkish_and_unicode() {
        assert_eq!(fold("IŞIK İstanbul ığdır"), "işik istanbul iğdir");
        assert_eq!(fold("ÀÉ ΑΒΓ Ж README.TXT"), "àé αβγ ж readme.txt");
    }
}
