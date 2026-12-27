//! Small glob matcher for name queries, exclusions and ignore files.

/// `*` and `?` match within the whole text. Used for file names.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    matches(pattern.as_bytes(), text.as_bytes(), false)
}
/// Ignore-file semantics: `*` and `?` stop at `/`, `**` crosses directories
/// and `[...]` matches one character.
pub fn path_glob(pattern: &str, text: &str) -> bool {
    matches(pattern.as_bytes(), text.as_bytes(), true)
}

fn char_len(b: u8) -> usize {
    match b {
        0..=0xbf => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}
/// Match a class starting after `[`. Returns its length and the result.
fn class(p: &[u8], text: &[u8]) -> Option<(usize, bool)> {
    let c = std::str::from_utf8(&text[..char_len(text[0]).min(text.len())])
        .ok()?
        .chars()
        .next()?;
    let s = std::str::from_utf8(p).ok()?;
    let mut chars = s.char_indices().peekable();
    let negated = chars.next_if(|(_, c)| matches!(c, '!' | '^')).is_some();
    let (mut found, mut first) = (false, true);
    while let Some((i, mut low)) = chars.next() {
        if low == ']' && !first {
            return Some((i + 1, found != negated));
        }
        first = false;
        if low == '\\' {
            low = chars.next()?.1;
        }
        let mut high = low;
        let mut ahead = chars.clone();
        if ahead.next().is_some_and(|(_, c)| c == '-')
            && let Some((_, end)) = ahead.next()
            && end != ']'
        {
            chars = ahead;
            high = if end == '\\' { chars.next()?.1 } else { end };
        }
        found |= (low..=high).contains(&c);
    }
    None
}

/// Iterative matching with at most two restart points, one for `*` and one
/// for `**`. Worst case time is bounded by pattern times text squared.
fn matches(p: &[u8], t: &[u8], path: bool) -> bool {
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    let mut deep: Option<(usize, usize)> = None;
    loop {
        if path && p[i..].starts_with(b"**") {
            let after = i + 2;
            if p.get(after) == Some(&b'/') {
                // `**/` also matches no directory at all.
                deep = Some((after + 1, j));
                i = after + 1;
            } else {
                deep = Some((after, j));
                i = after;
            }
            star = None;
            continue;
        }
        let step = match p.get(i) {
            Some(b'*') => {
                i += 1;
                star = Some((i, j));
                continue;
            }
            Some(b'?') if j < t.len() && !(path && t[j] == b'/') => Some((1, char_len(t[j]))),
            Some(b'[') if path && j < t.len() && t[j] != b'/' => {
                match class(&p[i + 1..], &t[j..]) {
                    Some((n, true)) => Some((n + 1, char_len(t[j]))),
                    Some((_, false)) => None,
                    None => (t[j] == b'[').then_some((1, 1)),
                }
            }
            Some(b'\\') if path && i + 1 < p.len() => {
                (t.get(j) == Some(&p[i + 1])).then_some((2, 1))
            }
            Some(c) => (t.get(j) == Some(c)).then_some((1, 1)),
            None if j == t.len() => return true,
            None => None,
        };
        if let Some((a, b)) = step {
            i += a;
            j += b;
            continue;
        }
        // Extend the innermost wildcard that still can grow.
        if let Some((at, from)) = &mut star
            && *from < t.len()
            && !(path && t[*from] == b'/')
        {
            *from += char_len(t[*from]);
            (i, j) = (*at, *from);
            continue;
        }
        let Some((at, from)) = &mut deep else {
            return false;
        };
        if *from >= t.len() {
            return false;
        }
        // `**/` restarts only at component boundaries.
        let boundary = p[..*at].ends_with(b"/");
        *from += 1;
        while *from < t.len() && boundary && t[*from - 1] != b'/' {
            *from += 1;
        }
        if boundary && t[*from - 1] != b'/' {
            return false;
        }
        star = None;
        (i, j) = (*at, *from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        for (p, t, expected) in [
            ("*.rs", "main.rs", true),
            ("*.rs", "main.rsx", false),
            ("a*b*c", "aXbYbZc", true),
            ("?", "ş", true),
            ("??", "ş", false),
            ("*", "", true),
            ("", "a", false),
            ("*a*a*a*a*a*b", &"a".repeat(200), false),
        ] {
            assert_eq!(wildcard(p, t), expected, "{p} {t}");
        }
    }
    #[test]
    fn paths() {
        for (p, t, expected) in [
            ("*.o", "a/b.o", false),
            ("**/*.o", "a/b.o", true),
            ("**/*.o", "b.o", true),
            ("a/**", "a/b/c", true),
            ("a/**/z", "a/z", true),
            ("a/**/z", "a/b/c/z", true),
            ("a/**/z", "a/b/cz", false),
            ("[a-c]x[!0-9]", "bxy", true),
            ("[a-c]x[!0-9]", "bx5", false),
            ("[]]", "]", true),
            ("x[", "x[", true),
            ("\\*", "*", true),
            ("\\*", "a", false),
            ("a?c", "a/c", false),
        ] {
            assert_eq!(path_glob(p, t), expected, "{p} {t}");
        }
    }
}
