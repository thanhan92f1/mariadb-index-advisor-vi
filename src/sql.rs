//! Splitting SQL scripts into statements and parsing them one by one, so a
//! single unsupported statement (for example in a `mysqldump` file) does not
//! stop the analysis.

use sqlparser::ast::Statement;
use sqlparser::dialect::MySqlDialect;
use sqlparser::parser::Parser;

/// One statement of a script: its text and the parse result.
#[derive(Debug)]
pub struct Parsed {
    pub text: String,
    pub result: Result<Statement, String>,
}

/// Splits a script on `;` outside quotes and comments; comments are dropped.
pub fn split_statements(script: &str) -> Vec<String> {
    let chars: Vec<char> = script.chars().collect();
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\'' || c == '"' || c == '`' {
            let end = quoted_end(&chars, i + 1, c);
            current.extend(&chars[i..end]);
            i = end;
        } else if c == '#' || (c == '-' && next == Some('-') && is_space_or_end(&chars, i + 2)) {
            i = line_end(&chars, i);
            current.push(' ');
        } else if c == '/' && next == Some('*') {
            i = block_comment_end(&chars, i + 2);
            current.push(' ');
        } else if c == ';' {
            push_statement(&mut statements, &mut current);
            i += 1;
        } else {
            current.push(c);
            i += 1;
        }
    }
    push_statement(&mut statements, &mut current);
    statements
}

fn push_statement(statements: &mut Vec<String>, current: &mut String) {
    let text = current.trim();
    if !text.is_empty() {
        statements.push(text.to_owned());
    }
    current.clear();
}

fn is_space_or_end(chars: &[char], i: usize) -> bool {
    chars.get(i).is_none_or(|c| c.is_whitespace())
}

fn quoted_end(chars: &[char], mut i: usize, quote: char) -> usize {
    while i < chars.len() {
        let c = chars[i];
        let escaped =
            (c == '\\' && quote != '`') || (c == quote && chars.get(i + 1) == Some(&quote));
        if escaped {
            i += 2;
        } else if c == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    chars.len()
}

fn line_end(chars: &[char], start: usize) -> usize {
    chars[start..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |p| start + p)
}

fn block_comment_end(chars: &[char], mut i: usize) -> usize {
    while i + 1 < chars.len() {
        if chars[i] == '*' && chars[i + 1] == '/' {
            return i + 2;
        }
        i += 1;
    }
    chars.len()
}

/// Parses every statement of `script` with the MySQL/MariaDB dialect.
pub fn parse_script(script: &str) -> Vec<Parsed> {
    let dialect = MySqlDialect {};
    split_statements(script)
        .into_iter()
        .map(|text| {
            let result = Parser::parse_sql(&dialect, &text)
                .map_err(|e| e.to_string())
                .and_then(|mut statements| match statements.len() {
                    1 => Ok(statements.remove(0)),
                    n => Err(format!("expected one statement, found {n}")),
                });
            Parsed { text, result }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_outside_quotes_and_comments() {
        let script = "SELECT ';' FROM t; -- a; comment\nSELECT `a;b` FROM u /* x; y */ WHERE c = 'it''s;';\n# done;\n";
        assert_eq!(
            split_statements(script),
            [
                "SELECT ';' FROM t",
                "SELECT `a;b` FROM u   WHERE c = 'it''s;'"
            ]
        );
    }

    #[test]
    fn parses_each_statement_separately() {
        let parsed = parse_script("SELECT 1; THIS IS NOT SQL; SELECT 2");
        assert_eq!(parsed.len(), 3);
        assert!(parsed[0].result.is_ok());
        assert!(parsed[1].result.is_err());
        assert!(parsed[2].result.is_ok());
    }
}
