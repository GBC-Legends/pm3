//! The `.env` format of pm3: `KEY=value` lines, optional `export `, `#`
//! comments, values in double quotes (with `\n`, `\t`, `\"`, `\\`, `\$`
//! escapes) or single quotes (literal). No `$VAR` expansion: what is written
//! is what the process gets. Used for each process's `.env` and for
//! `pm3 start --env-file`.

use crate::config::validate_env;
use std::collections::BTreeMap;

fn parse_value(raw: &str, line: usize) -> Result<String, String> {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        loop {
            match chars.next() {
                None => return Err(format!("line {line}: missing closing \"")),
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(c @ ('"' | '\\' | '$' | '\'')) => out.push(c),
                    Some(c) => return Err(format!("line {line}: unknown escape \\{c}")),
                    None => return Err(format!("line {line}: missing closing \"")),
                },
                Some(c) => out.push(c),
            }
        }
        let tail = chars.as_str().trim();
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(format!("line {line}: text after the closing quote"));
        }
        Ok(out)
    } else if let Some(rest) = raw.strip_prefix('\'') {
        let Some((value, tail)) = rest.split_once('\'') else {
            return Err(format!("line {line}: missing closing '"));
        };
        let tail = tail.trim();
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(format!("line {line}: text after the closing quote"));
        }
        Ok(value.to_string())
    } else {
        // Unquoted: up to a ` #` comment.
        let value = match raw.find(" #") {
            Some(i) => &raw[..i],
            None => raw,
        };
        Ok(value.trim_end().to_string())
    }
}

/// Parses a whole file. Later lines win over earlier ones for the same key.
pub fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut vars = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {n}: expected KEY=value"));
        };
        let key = key.trim();
        if key
            .chars()
            .any(|c| c.is_whitespace() || "\"'#$".contains(c))
        {
            return Err(format!("line {n}: invalid variable name '{key}'"));
        }
        let value = parse_value(value, n)?;
        validate_env(key, &value).map_err(|e| format!("line {n}: {e}"))?;
        vars.insert(key.to_string(), value);
    }
    Ok(vars)
}

fn quote(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:,@+%=".contains(c));
    if plain {
        return value.to_string();
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn line(key: &str, value: &str) -> String {
    format!("{key}={}", quote(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quotes_comments_and_export() {
        let text = "\u{feff}# c\n\nexport A=1\nB = two words # note\nC=\"x \\\"y\\\" \\n \\$HOME\"\nD='$HOME \\n'\nE=\nA=3\n";
        let vars = parse(text).unwrap();
        let get = |k: &str| vars.get(k).map(String::as_str);
        assert_eq!(get("A"), Some("3"));
        assert_eq!(get("B"), Some("two words"));
        assert_eq!(get("C"), Some("x \"y\" \n $HOME"));
        assert_eq!(get("D"), Some("$HOME \\n"));
        assert_eq!(get("E"), Some(""));
    }

    #[test]
    fn rejects_broken_lines() {
        for bad in ["NOVALUE", "A=\"open", "MY KEY=x", "A='x' y", "A=\"\\q\""] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn written_values_read_back_unchanged() {
        let values = [
            "plain",
            "",
            "with space",
            "q\"uo'te",
            "back\\slash",
            "$NOT_EXPANDED",
            "a\nb\tc",
            "x # y",
            "ünï",
        ];
        let text: String = values
            .iter()
            .enumerate()
            .map(|(i, v)| line(&format!("K{i}"), v) + "\n")
            .collect();
        let vars = parse(&text).unwrap();
        for (i, v) in values.iter().enumerate() {
            assert_eq!(vars[&format!("K{i}")], *v);
        }
    }
}
