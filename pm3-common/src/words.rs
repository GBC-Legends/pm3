//! `run "node server.js --port 3000"`: one string split into words the way a
//! shell would (quotes, backslashes), but no shell is started: no variables,
//! globs, pipes or redirections.

/// Splits `text` into words: whitespace separates them, `'...'` is literal,
/// `"..."` keeps spaces and understands `\"`, `\\`, `\$` and `` \` ``, and a
/// backslash outside quotes escapes the next character.
pub fn split(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    // A word exists even when it is empty (`''`).
    let mut started = false;
    // Words written without quotes or escapes, where `|` and the like are operators.
    let mut bare = Vec::new();
    let mut plain = true;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    bare.push(plain);
                    started = false;
                    plain = true;
                }
            }
            '\'' => {
                started = true;
                plain = false;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(format!("missing closing ' in: {text}")),
                    }
                }
            }
            '"' => {
                started = true;
                plain = false;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => word.push(c),
                            Some(c) => {
                                word.push('\\');
                                word.push(c);
                            }
                            None => return Err(format!("missing closing \" in: {text}")),
                        },
                        Some(c) => word.push(c),
                        None => return Err(format!("missing closing \" in: {text}")),
                    }
                }
            }
            '\\' => {
                started = true;
                plain = false;
                match chars.next() {
                    Some(c) => word.push(c),
                    None => return Err(format!("a lone \\ at the end of: {text}")),
                }
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
        bare.push(plain);
    }
    if let Some(op) = words
        .iter()
        .zip(&bare)
        .filter(|(_, bare)| **bare)
        .map(|(w, _)| w)
        .find(|w| matches!(w.as_str(), "|" | "||" | "&&" | ";" | ">" | ">>" | "<" | "&"))
    {
        return Err(format!(
            "'{op}' is shell syntax, and run starts no shell; write run \"sh\" \"-c\" \"...\" for that"
        ));
    }
    Ok(words)
}

/// One word as [`split`] reads it back: as it is when that is safe, else
/// in single quotes.
pub fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_' | '.' | '/' | ':' | '=' | ',' | '@' | '+' | '%')
        });
    if plain {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', r#"'"'"'"#))
}

/// Words joined so that [`split`] gives them back.
pub fn join(words: &[String]) -> String {
    words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_a_shell() {
        assert_eq!(
            split("node server.js --port 3000").unwrap(),
            ["node", "server.js", "--port", "3000"]
        );
        assert_eq!(
            split("  a   'b c'  \"d \\\" e\" f\\ g ''").unwrap(),
            ["a", "b c", "d \" e", "f g", ""]
        );
        assert_eq!(
            split("echo \"$HOME\" '$X'").unwrap(),
            ["echo", "$HOME", "$X"]
        );
        assert!(split("a 'b").is_err());
        assert!(split("a \"b").is_err());
        let err = split("node a.js | tee x").unwrap_err();
        assert!(err.contains("starts no shell"), "{err}");
        assert!(split("").unwrap().is_empty());
        assert_eq!(split("echo '|' \\;").unwrap(), ["echo", "|", ";"]);
    }

    #[test]
    fn join_round_trips() {
        for words in [
            vec!["node", "server.js"],
            vec!["/my dir/x", "", "it's", "a\"b", "$HOME", "tab\there", "#x"],
        ] {
            let words: Vec<String> = words.into_iter().map(String::from).collect();
            assert_eq!(split(&join(&words)).unwrap(), words, "{}", join(&words));
        }
        assert_eq!(join(&["node".into(), "a b.js".into()]), "node 'a b.js'");
    }
}
