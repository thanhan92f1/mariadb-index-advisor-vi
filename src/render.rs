//! Text (Vietnamese/English), JSON and SQL output.

use std::fmt::Write as _;

use crate::advise::{MissingFkIndex, QueryStatus, Redundant, Report, Suggestion};
use crate::analyze::Note;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Text,
    Json,
    Sql,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Lang {
    Vi,
    En,
}

impl Lang {
    pub fn pick(self, vi: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Vi => vi,
            Self::En => en,
        }
    }
}

pub fn render(report: &Report, format: Format, lang: Lang) -> String {
    match format {
        Format::Json => {
            let mut json =
                serde_json::to_string_pretty(report).expect("report contains only plain data");
            json.push('\n');
            json
        }
        Format::Sql => render_sql(report, lang),
        Format::Text => render_text(report, lang),
    }
}

/// Quotes an identifier with backticks.
pub fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn column_list(columns: &[String]) -> String {
    columns
        .iter()
        .map(|c| quote(c))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn add_index_ddl(table: &str, name: &str, columns: &[String], drop: Option<&str>) -> String {
    let drop = drop.map_or_else(String::new, |d| format!("DROP INDEX {}, ", quote(d)));
    format!(
        "ALTER TABLE {} {drop}ADD INDEX {} ({}), ALGORITHM=INPLACE, LOCK=NONE;",
        quote(table),
        quote(name),
        column_list(columns)
    )
}

pub fn drop_index_ddl(table: &str, name: &str) -> String {
    format!("ALTER TABLE {} DROP INDEX {};", quote(table), quote(name))
}

fn suggestion_reason(s: &Suggestion, lang: Lang) -> String {
    let mut parts = Vec::new();
    if !s.equality.is_empty() {
        parts.push(format!(
            "{} {}",
            lang.pick("so sánh bằng trên", "equality on"),
            s.equality.join(", ")
        ));
    }
    if !s.sort.is_empty() {
        parts.push(format!(
            "{} {}",
            lang.pick("sắp xếp/gom nhóm theo", "sort/group by"),
            s.sort.join(", ")
        ));
    }
    if let Some(range) = &s.range {
        parts.push(format!(
            "{} {range}",
            lang.pick("điều kiện khoảng trên", "range condition on")
        ));
    }
    parts.join("; ")
}

fn query_list(numbers: &[usize]) -> String {
    numbers
        .iter()
        .map(|n| format!("#{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn redundant_text(r: &Redundant, lang: Lang) -> String {
    format!(
        "{}.{} ({}) {} {}",
        r.table,
        r.index,
        r.columns.join(", "),
        lang.pick("bị bao bởi", "is covered by"),
        r.covered_by
    )
}

fn fk_text(m: &MissingFkIndex, lang: Lang) -> String {
    let constraint = m
        .constraint
        .as_deref()
        .map_or_else(String::new, |c| format!(" [{c}]"));
    let explanation = lang.pick(
            ": khoá ngoại chưa có chỉ mục khai báo rõ (InnoDB sẽ tự tạo chỉ mục ẩn; nên đặt tên và quản lý nó).",
            ": foreign key without an explicit index (InnoDB creates a hidden one; better to name and manage it).",
    );
    format!(
        "{} ({}) → {}{constraint}{explanation}",
        m.table,
        m.columns.join(", "),
        m.ref_table
    )
}

pub fn note_text(note: &Note, lang: Lang) -> String {
    match (note, lang) {
        (Note::FunctionOnColumn(c), Lang::Vi) => format!(
            "cột {c} bị bọc trong hàm/biểu thức nên không dùng được chỉ mục; hãy so sánh trực tiếp trên cột (ví dụ dùng khoảng thời gian thay cho DATE({c}))"
        ),
        (Note::FunctionOnColumn(c), Lang::En) => format!(
            "column {c} is wrapped in a function/expression, so no index can be used; compare the bare column (e.g. a time range instead of DATE({c}))"
        ),
        (Note::LeadingWildcard(c), Lang::Vi) => format!(
            "LIKE bắt đầu bằng ký tự đại diện trên {c} không dùng được chỉ mục B-tree; cân nhắc FULLTEXT"
        ),
        (Note::LeadingWildcard(c), Lang::En) => format!(
            "LIKE with a leading wildcard on {c} cannot use a B-tree index; consider FULLTEXT"
        ),
        (Note::OrCondition, Lang::Vi) => "có điều kiện OR: chỉ mục ghép khó dùng; cân nhắc tách thành UNION hoặc kiểm tra index_merge trong EXPLAIN".to_owned(),
        (Note::OrCondition, Lang::En) => "OR condition: composite indexes rarely help; consider a UNION rewrite or check index_merge in EXPLAIN".to_owned(),
        (Note::UnknownTable(t), Lang::Vi) => format!("bảng {t} không có trong schema"),
        (Note::UnknownTable(t), Lang::En) => format!("table {t} is not in the schema"),
        (Note::UnknownColumn(t, c), Lang::Vi) => format!("cột {t}.{c} không có trong schema"),
        (Note::UnknownColumn(t, c), Lang::En) => format!("column {t}.{c} is not in the schema"),
    }
}

fn status_text(status: &QueryStatus, lang: Lang) -> String {
    match status {
        QueryStatus::Suggested { indexes } => {
            format!(
                "{} {}",
                lang.pick("đề xuất", "suggested"),
                indexes.join(", ")
            )
        }
        QueryStatus::Covered { indexes } => format!(
            "{} {}",
            lang.pick("đã có chỉ mục phù hợp:", "already covered by"),
            indexes.join(", ")
        ),
        QueryStatus::NothingToIndex => lang
            .pick("không có cột nào cần chỉ mục", "nothing to index")
            .to_owned(),
        QueryStatus::Skipped => lang
            .pick(
                "bỏ qua (không phải SELECT/UPDATE/DELETE)",
                "skipped (not SELECT/UPDATE/DELETE)",
            )
            .to_owned(),
        QueryStatus::ParseError { message } => {
            format!("{} {message}", lang.pick("lỗi cú pháp:", "parse error:"))
        }
    }
}

fn shorten(sql: &str, max: usize) -> String {
    let flat = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let mut cut: String = flat.chars().take(max - 1).collect();
        cut.push('…');
        cut
    }
}

fn section(out: &mut String, title: &str, count: usize) {
    let _ = writeln!(out, "\n{title} ({count})");
    let _ = writeln!(
        out,
        "{}",
        "=".repeat(title.chars().count() + count.to_string().len() + 3)
    );
}

fn render_text(report: &Report, lang: Lang) -> String {
    let mut out = format!(
        "{} {} {}, {} {}.\n",
        lang.pick("Đã phân tích", "Analysed"),
        report.tables,
        lang.pick("bảng", "tables"),
        report.queries.len(),
        lang.pick("câu lệnh", "statements")
    );

    section(
        &mut out,
        lang.pick("Đề xuất chỉ mục", "Index suggestions"),
        report.suggestions.len(),
    );
    for (i, s) in report.suggestions.iter().enumerate() {
        let _ = writeln!(
            out,
            "{}. {} ({}): {}",
            i + 1,
            s.table,
            s.columns.join(", "),
            s.name
        );
        let _ = writeln!(
            out,
            "   {}: {}.",
            lang.pick("Lý do", "Why"),
            suggestion_reason(s, lang)
        );
        let _ = writeln!(
            out,
            "   {}: {}",
            lang.pick("Có lợi cho câu lệnh", "Helps statements"),
            query_list(&s.queries)
        );
        if let Some(old) = &s.replaces {
            let _ = writeln!(
                out,
                "   {} {old} {}",
                lang.pick("Thay thế chỉ mục", "Replaces index"),
                lang.pick(
                    "(là tiền tố của chỉ mục mới).",
                    "(a prefix of the new index)."
                )
            );
        }
        let _ = writeln!(
            out,
            "   {}",
            add_index_ddl(&s.table, &s.name, &s.columns, s.replaces.as_deref())
        );
    }

    section(
        &mut out,
        lang.pick("Chỉ mục thừa", "Redundant indexes"),
        report.redundant.len(),
    );
    for (i, r) in report.redundant.iter().enumerate() {
        let _ = writeln!(out, "{}. {}.", i + 1, redundant_text(r, lang));
        let _ = writeln!(out, "   {}", drop_index_ddl(&r.table, &r.index));
    }

    section(
        &mut out,
        lang.pick(
            "Khoá ngoại chưa có chỉ mục",
            "Foreign keys without an index",
        ),
        report.missing_fk_indexes.len(),
    );
    for (i, m) in report.missing_fk_indexes.iter().enumerate() {
        let _ = writeln!(out, "{}. {}", i + 1, fk_text(m, lang));
        let _ = writeln!(
            out,
            "   {}",
            add_index_ddl(&m.table, &m.name, &m.columns, None)
        );
    }

    section(
        &mut out,
        lang.pick("Từng câu lệnh", "Per statement"),
        report.queries.len(),
    );
    for q in &report.queries {
        let _ = writeln!(out, "#{} {}", q.number, shorten(&q.sql, 100));
        let _ = writeln!(out, "   → {}", status_text(&q.status, lang));
        for note in &q.notes {
            let _ = writeln!(out, "   ! {}", note_text(note, lang));
        }
    }
    out
}

fn render_sql(report: &Report, lang: Lang) -> String {
    let mut out = String::from(lang.pick(
        "-- Đề xuất của mariadb-index-advisor-vi. Hãy xem xét và thử trên môi trường kiểm thử trước khi chạy.\n",
        "-- Suggestions from mariadb-index-advisor-vi. Review and test before running in production.\n",
    ));
    for s in &report.suggestions {
        let _ = writeln!(
            out,
            "\n-- {} ({})",
            suggestion_reason(s, lang),
            query_list(&s.queries)
        );
        let _ = writeln!(
            out,
            "{}",
            add_index_ddl(&s.table, &s.name, &s.columns, s.replaces.as_deref())
        );
    }
    for m in &report.missing_fk_indexes {
        let _ = writeln!(out, "\n-- {}", fk_text(m, lang));
        let _ = writeln!(
            out,
            "{}",
            add_index_ddl(&m.table, &m.name, &m.columns, None)
        );
    }
    for r in &report.redundant {
        let _ = writeln!(
            out,
            "\n-- {}. {}",
            redundant_text(r, lang),
            lang.pick("Kiểm tra trước khi xoá:", "Check before dropping:")
        );
        let _ = writeln!(out, "-- {}", drop_index_ddl(&r.table, &r.index));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddl_quotes_identifiers() {
        assert_eq!(
            add_index_ddl("đơn`hàng", "idx_a", &["a".to_owned(), "b".to_owned()], Some("old")),
            "ALTER TABLE `đơn``hàng` DROP INDEX `old`, ADD INDEX `idx_a` (`a`, `b`), ALGORITHM=INPLACE, LOCK=NONE;"
        );
        assert_eq!(drop_index_ddl("t", "i"), "ALTER TABLE `t` DROP INDEX `i`;");
    }

    #[test]
    fn shortens_long_sql() {
        assert_eq!(shorten("SELECT  *\n FROM t", 100), "SELECT * FROM t");
        assert_eq!(shorten("SELECT * FROM bang_dai", 10), "SELECT * …");
    }
}
