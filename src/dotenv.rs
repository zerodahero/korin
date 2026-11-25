//! Dotenv files, read as npm `dotenv` reads them by default, so `env.NAME` sees the values a
//! Node.js tool loads from the same file.
//!
//! The rules follow `parse` in npm `dotenv` 18: its `LINE` pattern finds each entry, then the
//! value is trimmed, one pair of matching outer quotes is removed, and in a double-quoted value
//! `\n` and `\r` become a line feed and a carriage return. There is no `${VAR}` expansion, and
//! a key given twice keeps its last value.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The entries of a dotenv file.
pub fn parse(src: &str) -> HashMap<String, String> {
    // npm dotenv's `LINE`, with `\w` spelled out as the ASCII class JavaScript means by it,
    // and `\s` as JavaScript's, which also matches a byte order mark (U+FEFF).
    static LINE: OnceLock<regex::Regex> = OnceLock::new();
    let line = LINE.get_or_init(|| {
        let pattern = concat!(
            r"(?m)(?:^|^)\s*(?:export\s+)?([A-Za-z0-9_.-]+)(?:\s*=\s*?|:\s+?)",
            r#"(\s*'(?:\\'|[^'])*'|\s*"(?:\\"|[^"])*"|\s*`(?:\\`|[^`])*`|[^#\r\n]+)?"#,
            r"\s*(?:#.*)?(?:$|$)",
        )
        .replace(r"\s", r"[\s\x{FEFF}]");
        regex::Regex::new(&pattern).expect("the dotenv pattern compiles")
    });
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut entries = HashMap::new();
    for caps in line.captures_iter(&src) {
        let key = caps[1].to_string();
        // JavaScript's `trim` also removes a byte order mark.
        let value = caps
            .get(2)
            .map_or("", |m| m.as_str())
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        let quote = value.chars().next();
        let mut value = match quote {
            Some(q @ ('\'' | '"' | '`')) if value.len() >= 2 && value.ends_with(q) => {
                value[1..value.len() - 1].to_string()
            }
            _ => value.to_string(),
        };
        if quote == Some('"') {
            value = value.replace("\\n", "\n").replace("\\r", "\r");
        }
        entries.insert(key, value);
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::parse;

    /// Each expected value is what npm `dotenv` 18.0.8's `parse` returns for the same text.
    #[test]
    fn values_match_npm_dotenv() {
        let src = concat!(
            "# a comment\n",
            "PLAIN=value\n",
            "SPACED =  padded value   \n",
            "export EXPORTED=yes\n",
            "COLON: colon value\n",
            "HASH=dev#comment\n",
            "HASH_SPACE=dev # comment\n",
            "SQ='single # not a comment'\n",
            "DQ=\"double\\nline\\rret\"\n",
            "SQ_ESC='no\\nexpand'\n",
            "BT=`back tick`\n",
            "EMPTY=\n",
            "EMPTY_DQ=\"\"\n",
            "MULTI=\"first\nsecond\"\n",
            "DOTTED.KEY-1=ok\n",
            "DUP=one\n",
            "DUP=two\n",
            "URL=https://app.dev.example.io/\n",
            "  INDENTED=yes\n",
            "NOEQUALS\n",
            "INNER=\"a\"b\n",
        );
        let parsed = parse(src);
        let expected = [
            ("PLAIN", "value"),
            ("SPACED", "padded value"),
            ("EXPORTED", "yes"),
            ("COLON", "colon value"),
            ("HASH", "dev"),
            ("HASH_SPACE", "dev"),
            ("SQ", "single # not a comment"),
            ("DQ", "double\nline\rret"),
            ("SQ_ESC", "no\\nexpand"),
            ("BT", "back tick"),
            ("EMPTY", ""),
            ("EMPTY_DQ", ""),
            ("MULTI", "first\nsecond"),
            ("DOTTED.KEY-1", "ok"),
            ("DUP", "two"),
            ("URL", "https://app.dev.example.io/"),
            ("INDENTED", "yes"),
            ("INNER", "\"a\"b"),
        ];
        for (key, value) in expected {
            assert_eq!(parsed.get(key).map(String::as_str), Some(value), "{key}");
        }
        assert_eq!(parsed.len(), expected.len(), "{parsed:?}");
    }

    #[test]
    fn crlf_line_ends_read_as_lf() {
        let parsed = parse("CRLF=yes\r\nNEXT=two\r\n");
        assert_eq!(parsed["CRLF"], "yes");
        assert_eq!(parsed["NEXT"], "two");
    }

    /// npm `dotenv` reads the first key of a file saved with a byte order mark.
    #[test]
    fn a_byte_order_mark_keeps_the_first_key() {
        let parsed = parse("\u{feff}FIRST=one\nSECOND=two\n");
        assert_eq!(parsed["FIRST"], "one");
        assert_eq!(parsed["SECOND"], "two");
    }

    #[test]
    fn no_variable_expansion() {
        let parsed = parse("A=1\nB=${A}-x\n");
        assert_eq!(parsed["B"], "${A}-x");
    }
}
