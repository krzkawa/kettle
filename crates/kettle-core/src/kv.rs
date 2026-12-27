//! Valve's KeyValues text format: used by app metadata, `libraryfolders.vdf`
//! and `appmanifest_*.acf`.

use anyhow::{Result, bail};
use std::iter::Peekable;
use std::str::Chars;

const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Table(Table),
}

/// An ordered list of entries. Keys are matched without regard to case.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table(pub Vec<(String, Value)>);

impl Table {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Text(text) => Some(text),
            Value::Table(_) => None,
        }
    }

    pub fn table(&self, key: &str) -> Option<&Table> {
        match self.get(key)? {
            Value::Table(table) => Some(table),
            Value::Text(_) => None,
        }
    }

    pub fn number<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.text(key)?.trim().parse().ok()
    }

    pub fn flag(&self, key: &str) -> bool {
        self.text(key).is_some_and(|v| v.trim() == "1")
    }

    pub fn tables(&self) -> impl Iterator<Item = (&str, &Table)> {
        self.0.iter().filter_map(|(k, v)| match v {
            Value::Table(table) => Some((k.as_str(), table)),
            Value::Text(_) => None,
        })
    }
}

/// Parse a document into a table holding its root entries.
pub fn parse(input: &str) -> Result<Table> {
    let input = input.trim_start_matches('\u{feff}').trim_end_matches('\0');
    let mut lexer = Lexer {
        chars: input.chars().peekable(),
    };
    parse_table(&mut lexer, 0)
}

fn parse_table(lexer: &mut Lexer, depth: usize) -> Result<Table> {
    if depth > MAX_DEPTH {
        bail!("KeyValues data is nested too deeply");
    }
    let mut table = Table::default();
    loop {
        let key = match lexer.next_token()? {
            Some(Token::Text(key)) => key,
            Some(Token::Condition) => continue,
            Some(Token::Close) if depth > 0 => return Ok(table),
            None if depth == 0 => return Ok(table),
            None => bail!("KeyValues data ended inside a section"),
            Some(token) => bail!("unexpected {token:?} in KeyValues data"),
        };
        let mut token = lexer.next_token()?;
        while token == Some(Token::Condition) {
            token = lexer.next_token()?;
        }
        let value = match token {
            Some(Token::Text(text)) => Value::Text(text),
            Some(Token::Open) => Value::Table(parse_table(lexer, depth + 1)?),
            _ => bail!("KeyValues key {key:?} has no value"),
        };
        table.0.push((key, value));
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Open,
    Close,
    /// A platform condition such as `[$WIN32]`, which we ignore.
    Condition,
}

struct Lexer<'a> {
    chars: Peekable<Chars<'a>>,
}

impl Lexer<'_> {
    fn next_token(&mut self) -> Result<Option<Token>> {
        loop {
            let Some(c) = self.chars.next() else {
                return Ok(None);
            };
            return Ok(Some(match c {
                c if c.is_whitespace() => continue,
                '/' if self.chars.peek() == Some(&'/') => {
                    self.chars.by_ref().find(|c| *c == '\n');
                    continue;
                }
                '{' => Token::Open,
                '}' => Token::Close,
                '[' => {
                    self.chars.by_ref().find(|c| *c == ']' || *c == '\n');
                    Token::Condition
                }
                '"' => Token::Text(self.quoted()?),
                first => {
                    let mut text = String::from(first);
                    while let Some(c) = self
                        .chars
                        .next_if(|c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"'))
                    {
                        text.push(c);
                    }
                    Token::Text(text)
                }
            }));
        }
    }

    fn quoted(&mut self) -> Result<String> {
        let mut text = String::new();
        while let Some(c) = self.chars.next() {
            match c {
                '"' => return Ok(text),
                '\\' => match self.chars.next() {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some(c @ ('\\' | '"')) => text.push(c),
                    // Not an escape Valve uses, so the backslash is literal.
                    Some(c) => text.extend(['\\', c]),
                    None => break,
                },
                c => text.push(c),
            }
        }
        bail!("KeyValues string is never closed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_sections() {
        let doc = parse(
            "\"AppState\"\n{\n\t\"appid\"\t\"400\"\n\t\"UserConfig\"\n\t{\n\t\t\"language\"\t\"polish\"\n\t}\n}\n\0",
        )
        .unwrap();
        let app = doc.table("appstate").unwrap();
        assert_eq!(app.number::<u32>("AppID"), Some(400));
        assert_eq!(
            app.table("UserConfig").unwrap().text("language"),
            Some("polish")
        );
    }

    #[test]
    fn handles_escapes_comments_and_conditions() {
        let doc =
            parse("// note\n\"path\" \"C:\\\\Games\\\\\\\"x\\\"\" [$WIN32]\nbare word").unwrap();
        assert_eq!(doc.text("path"), Some("C:\\Games\\\"x\""));
        assert_eq!(doc.text("bare"), Some("word"));
    }

    #[test]
    fn rejects_broken_input() {
        assert!(parse("\"a\" { \"b\" \"c\"").is_err());
        assert!(parse("\"a").is_err());
        assert!(parse("}").is_err());
        assert!(parse("\"key\"").is_err());
        assert!(parse(&"a {".repeat(10_000)).is_err());
    }
}
