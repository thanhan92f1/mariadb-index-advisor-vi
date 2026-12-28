use std::fs;
use std::io::{self, Read, Write};
use std::process::ExitCode;

use clap::Parser;
use mariadb_index_advisor_vi::advise::{advise, Options};
use mariadb_index_advisor_vi::render::{render, Format, Lang};
use mariadb_index_advisor_vi::schema::Schema;
use mariadb_index_advisor_vi::sql::parse_script;

/// Propose MariaDB indexes from schema DDL and queries, offline.
#[derive(Debug, Parser)]
#[command(name = "mariadb-index-advisor-vi", version, args_override_self = true)]
struct Cli {
    /// Schema DDL files (CREATE TABLE / CREATE INDEX / ALTER TABLE ... ADD).
    #[arg(short, long = "schema", required = true)]
    schema: Vec<String>,
    /// Files with queries separated by `;` (`-` = standard input).
    queries: Vec<String>,
    /// Output format.
    #[arg(short, long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Language of explanations.
    #[arg(long, value_enum, default_value_t = Lang::Vi)]
    lang: Lang,
    /// Maximum number of columns in a suggested index.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=16))]
    max_columns: u8,
    /// Exit with status 1 when indexes are suggested or foreign keys lack an index.
    #[arg(long)]
    fail_on_suggestions: bool,
}

fn read(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut text = String::new();
        io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("stdin: {e}"))?;
        Ok(text)
    } else {
        fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
    }
}

fn load_schema(paths: &[String], lang: Lang) -> Result<Schema, String> {
    let mut schema = Schema::default();
    for path in paths {
        for parsed in parse_script(&read(path)?) {
            let is_ddl = ["create", "alter"].iter().any(|kw| {
                parsed
                    .text
                    .get(..kw.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(kw))
            });
            match parsed.result {
                Ok(statement) => {
                    if !schema.apply(&statement) {
                        eprintln!(
                            "{}: {path}: {}",
                            lang.pick("cảnh báo", "warning"),
                            lang.pick(
                                "bỏ qua câu lệnh cho bảng chưa khai báo",
                                "skipped statement for an undeclared table"
                            )
                        );
                    }
                }
                Err(message) if is_ddl => eprintln!(
                    "{}: {path}: {} ({message})",
                    lang.pick("cảnh báo", "warning"),
                    lang.pick(
                        "không phân tích được câu lệnh DDL",
                        "could not parse a DDL statement"
                    )
                ),
                Err(_) => {}
            }
        }
    }
    Ok(schema)
}

fn run(cli: &Cli) -> Result<(String, bool), String> {
    let schema = load_schema(&cli.schema, cli.lang)?;
    let mut queries = Vec::new();
    for path in &cli.queries {
        queries.extend(parse_script(&read(path)?));
    }
    let options = Options {
        max_columns: usize::from(cli.max_columns),
    };
    let report = advise(&schema, &queries, options);
    let has_findings = !report.suggestions.is_empty() || !report.missing_fk_indexes.is_empty();
    Ok((render(&report, cli.format, cli.lang), has_findings))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok((output, has_findings)) => {
            if io::stdout().lock().write_all(output.as_bytes()).is_err() {
                return ExitCode::FAILURE;
            }
            if cli.fail_on_suggestions && has_findings {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(message) => {
            eprintln!("{}: {message}", cli.lang.pick("lỗi", "error"));
            ExitCode::from(2)
        }
    }
}
