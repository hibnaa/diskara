//! `.gitignore` rules. The last matching rule of the deepest file wins, and
//! nothing below an ignored directory can be included again.
use crate::glob::path_glob;

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    glob: String,
    negated: bool,
    directory: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules(Vec<Rule>);
impl Rules {
    pub fn parse(text: &str) -> Self {
        let mut rules = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let mut line = line.trim_end_matches('\r');
            // Trailing spaces count only when escaped.
            while line.ends_with(' ') && !line.ends_with("\\ ") {
                line = &line[..line.len() - 1];
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (negated, line) = match line.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            let (directory, line) = match line.strip_suffix('/') {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            if line.is_empty() {
                continue;
            }
            // A separator anywhere but at the end ties the rule to its file.
            let glob = match line.strip_prefix('/') {
                Some(rest) => rest.to_owned(),
                None if line.contains('/') => line.to_owned(),
                None => format!("**/{line}"),
            };
            rules.push(Rule {
                glob,
                negated,
                directory,
            });
        }
        Self(rules)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// `Some(true)` to ignore, `Some(false)` to include explicitly. `path` is
    /// relative to the ignore file and uses `/`.
    pub fn decide(&self, path: &str, directory: bool) -> Option<bool> {
        self.0
            .iter()
            .rev()
            .find(|r| (directory || !r.directory) && path_glob(&r.glob, path))
            .map(|r| !r.negated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_anchors_and_directories() {
        let r = Rules::parse(
            "# c\n*.log\n!keep.log\n/build\nout/\nsrc/*.tmp\ndoc/**/x\n\\#a\ntrail  \n",
        );
        for (path, dir, expected) in [
            ("a.log", false, Some(true)),
            ("d/a.log", false, Some(true)),
            ("d/keep.log", false, Some(false)),
            ("build", true, Some(true)),
            ("d/build", true, None),
            ("d/out", true, Some(true)),
            ("d/out", false, None),
            ("src/a.tmp", false, Some(true)),
            ("src/b/a.tmp", false, None),
            ("doc/a/b/x", false, Some(true)),
            ("#a", false, Some(true)),
            ("trail", false, Some(true)),
        ] {
            assert_eq!(r.decide(path, dir), expected, "{path}");
        }
    }
}
