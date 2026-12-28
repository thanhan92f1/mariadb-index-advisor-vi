//! Turns column usage into index suggestions and audits existing indexes.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::analyze::{analyze, Note, TableUsage};
use crate::schema::{Index, IndexKind, Schema, Table};
use crate::sql::Parsed;

/// A proposed composite index, ordered equality → sort → range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub table: String,
    pub name: String,
    pub columns: Vec<String>,
    pub equality: Vec<String>,
    pub sort: Vec<String>,
    pub range: Option<String>,
    /// 1-based numbers of the queries that benefit.
    pub queries: Vec<usize>,
    /// Existing non-unique index that is a left prefix of this one.
    pub replaces: Option<String>,
}

/// An index whose columns are a left prefix of another index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Redundant {
    pub table: String,
    pub index: String,
    pub columns: Vec<String>,
    pub covered_by: String,
}

/// A foreign key without an index starting with its columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingFkIndex {
    pub table: String,
    pub constraint: Option<String>,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QueryStatus {
    /// The query benefits from these suggestions.
    Suggested { indexes: Vec<String> },
    /// Existing indexes already match the access pattern.
    Covered { indexes: Vec<String> },
    /// Nothing indexable (no filter, sort or grouping on known columns).
    NothingToIndex,
    /// Not a SELECT/UPDATE/DELETE.
    Skipped,
    /// The statement could not be parsed.
    ParseError { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueryReport {
    pub number: usize,
    pub sql: String,
    #[serde(flatten)]
    pub status: QueryStatus,
    #[serde(skip)]
    pub notes: Vec<Note>,
    #[serde(rename = "notes")]
    pub note_codes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub tables: usize,
    pub suggestions: Vec<Suggestion>,
    pub redundant: Vec<Redundant>,
    pub missing_fk_indexes: Vec<MissingFkIndex>,
    pub queries: Vec<QueryReport>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub max_columns: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self { max_columns: 5 }
    }
}

/// A candidate before merging: which query wants which column order.
#[derive(Debug, Clone)]
struct Candidate {
    table: String,
    equality: Vec<String>,
    sort: Vec<String>,
    range: Option<String>,
    query: usize,
}

impl Candidate {
    fn columns(&self) -> Vec<String> {
        let mut columns = self.equality.clone();
        for c in self.sort.iter().chain(&self.range) {
            if !columns.contains(c) {
                columns.push(c.clone());
            }
        }
        columns
    }
}

/// Index candidates for one table reference.
///
/// The filter candidate puts equality columns first, then the sort (ORDER BY,
/// else GROUP BY), then one range column. When the table is joined, a second
/// candidate (join keys + equality + range) serves it as the inner table.
fn candidates(usage: &TableUsage, query: usize, max_columns: usize) -> Vec<Candidate> {
    let sort = if usage.sort.is_empty() {
        &usage.group
    } else {
        &usage.sort
    };
    // A joined table with only a range filter is rarely read through that index.
    let filter = build(usage, query, max_columns, usage.equality.clone(), sort)
        .filter(|c| usage.join.is_empty() || !c.equality.is_empty() || !c.sort.is_empty());
    let mut out: Vec<Candidate> = filter.into_iter().collect();
    if !usage.join.is_empty() {
        let mut equality = usage.join.clone();
        for c in &usage.equality {
            if !equality.contains(c) {
                equality.push(c.clone());
            }
        }
        out.extend(build(usage, query, max_columns, equality, &[]));
    }
    out
}

fn build(
    usage: &TableUsage,
    query: usize,
    max_columns: usize,
    mut equality: Vec<String>,
    sort: &[String],
) -> Option<Candidate> {
    let mut sort: Vec<String> = sort
        .iter()
        .filter(|s| !equality.contains(s))
        .cloned()
        .collect();
    let mut range = usage
        .range
        .iter()
        .find(|r| !equality.contains(r) && !sort.contains(r))
        .cloned();
    equality.truncate(max_columns);
    sort.truncate(max_columns - equality.len());
    if equality.len() + sort.len() >= max_columns {
        range = None;
    }
    let c = Candidate {
        table: usage.table.clone(),
        equality,
        sort,
        range,
        query,
    };
    (!c.columns().is_empty()).then_some(c)
}

/// A unique or primary key fully bound by equality: at most one row per lookup.
fn unique_lookup<'t>(table: &'t Table, candidate: &Candidate) -> Option<&'t Index> {
    table.indexes.iter().find(|i| {
        matches!(i.kind, IndexKind::Primary | IndexKind::Unique)
            && i.columns.iter().all(|c| candidate.equality.contains(c))
    })
}

fn is_prefix(prefix: &[String], of: &[String]) -> bool {
    prefix.len() <= of.len() && of[..prefix.len()] == *prefix
}

/// Existing B-tree index whose leading columns are `columns`.
fn covering_index<'t>(table: &'t Table, columns: &[String]) -> Option<&'t Index> {
    table
        .indexes
        .iter()
        .find(|i| i.is_btree() && is_prefix(columns, &i.columns))
}

/// `idx_<table>_<columns>`, at most 64 characters and unused in the table.
fn index_name(table: &Table, columns: &[String], taken: &[String]) -> String {
    let mut base = format!("idx_{}_{}", table.name, columns.join("_"));
    if base.chars().count() > 64 {
        let hash = columns
            .join(",")
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        base = format!(
            "{}_{:08x}",
            base.chars().take(55).collect::<String>(),
            hash as u32
        );
    }
    let free = |name: &str| !table.has_index_named(name) && !taken.iter().any(|t| t == name);
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|name| free(name))
        .expect("an unused name always exists")
}

fn note_code(note: &Note) -> String {
    match note {
        Note::FunctionOnColumn(c) => format!("function_on_column:{c}"),
        Note::LeadingWildcard(c) => format!("leading_wildcard:{c}"),
        Note::OrCondition => "or_condition".to_owned(),
        Note::UnknownTable(t) => format!("unknown_table:{t}"),
        Note::UnknownColumn(t, c) => format!("unknown_column:{t}.{c}"),
    }
}

/// Analyses all queries against the schema and builds the report.
pub fn advise(schema: &Schema, queries: &[Parsed], options: Options) -> Report {
    let mut all_candidates = Vec::new();
    let mut reports = Vec::new();
    for (i, parsed) in queries.iter().enumerate() {
        let number = i + 1;
        let (status, notes) = match &parsed.result {
            Err(message) => (
                QueryStatus::ParseError {
                    message: message.clone(),
                },
                Vec::new(),
            ),
            Ok(statement) => match analyze(statement, schema) {
                None => (QueryStatus::Skipped, Vec::new()),
                Some(analysis) => {
                    let status = query_status(
                        schema,
                        &analysis.usages,
                        number,
                        options,
                        &mut all_candidates,
                    );
                    (status, analysis.notes)
                }
            },
        };
        reports.push(QueryReport {
            number,
            sql: parsed.text.clone(),
            status,
            note_codes: notes.iter().map(note_code).collect(),
            notes,
        });
    }
    let suggestions = merge(schema, all_candidates);
    for report in &mut reports {
        if let QueryStatus::Suggested { indexes } = &mut report.status {
            *indexes = suggestions
                .iter()
                .filter(|s| s.queries.contains(&report.number))
                .map(|s| s.name.clone())
                .collect();
        }
    }
    Report {
        tables: schema.tables.len(),
        redundant: redundant_indexes(schema),
        missing_fk_indexes: missing_fk_indexes(schema, &suggestions),
        suggestions,
        queries: reports,
    }
}

fn query_status(
    schema: &Schema,
    usages: &[TableUsage],
    number: usize,
    options: Options,
    found: &mut Vec<Candidate>,
) -> QueryStatus {
    let mut covered = Vec::new();
    let mut suggested = false;
    for usage in usages {
        let Some(table) = schema.table(&usage.table) else {
            continue;
        };
        for candidate in candidates(usage, number, options.max_columns) {
            let existing = unique_lookup(table, &candidate)
                .or_else(|| covering_index(table, &candidate.columns()));
            match existing {
                Some(index) => {
                    let name = format!("{}.{}", table.name, index.name);
                    if !covered.contains(&name) {
                        covered.push(name);
                    }
                }
                None => {
                    found.push(candidate);
                    suggested = true;
                }
            }
        }
    }
    if suggested {
        QueryStatus::Suggested {
            indexes: Vec::new(),
        }
    } else if covered.is_empty() {
        QueryStatus::NothingToIndex
    } else {
        QueryStatus::Covered { indexes: covered }
    }
}

/// Merges identical candidates and drops those that are a prefix of another.
fn merge(schema: &Schema, candidates: Vec<Candidate>) -> Vec<Suggestion> {
    let mut by_key: BTreeMap<(String, Vec<String>), (Candidate, Vec<usize>)> = BTreeMap::new();
    for c in candidates {
        let key = (c.table.clone(), c.columns());
        let entry = by_key.entry(key).or_insert_with(|| (c.clone(), Vec::new()));
        if !entry.1.contains(&c.query) {
            entry.1.push(c.query);
        }
    }
    let keys: Vec<(String, Vec<String>)> = by_key.keys().cloned().collect();
    for (table, columns) in &keys {
        let wider = keys
            .iter()
            .filter(|(t, cols)| {
                t == table && cols.len() > columns.len() && is_prefix(columns, cols)
            })
            .max_by_key(|(_, cols)| cols.len())
            .cloned();
        if let Some(wider) = wider {
            let (_, queries) = by_key
                .remove(&(table.clone(), columns.clone()))
                .expect("key exists");
            let target = &mut by_key.get_mut(&wider).expect("wider key exists").1;
            for q in queries {
                if !target.contains(&q) {
                    target.push(q);
                }
            }
        }
    }
    let mut taken: Vec<String> = Vec::new();
    let mut suggestions = Vec::new();
    for ((table_name, columns), (c, mut queries)) in by_key {
        let table = schema
            .table(&table_name)
            .expect("candidates only for known tables");
        let name = index_name(table, &columns, &taken);
        taken.push(name.clone());
        queries.sort_unstable();
        let replaces = table
            .indexes
            .iter()
            .find(|i| i.kind == IndexKind::Index && is_prefix(&i.columns, &columns))
            .map(|i| i.name.clone());
        suggestions.push(Suggestion {
            table: table_name,
            name,
            columns,
            equality: c.equality,
            sort: c.sort,
            range: c.range,
            queries,
            replaces,
        });
    }
    suggestions
}

/// Non-unique indexes that are a left prefix of another B-tree index.
pub fn redundant_indexes(schema: &Schema) -> Vec<Redundant> {
    let mut out = Vec::new();
    for table in schema.tables.values() {
        for (i, index) in table.indexes.iter().enumerate() {
            if index.kind != IndexKind::Index {
                continue;
            }
            let covering = table.indexes.iter().enumerate().filter(|(j, other)| {
                *j != i
                    && other.is_btree()
                    && is_prefix(&index.columns, &other.columns)
                    // For identical columns, keep the first declared (or the unique/primary) one.
                    && (other.columns.len() > index.columns.len()
                        || other.kind != IndexKind::Index
                        || *j < i)
            });
            let covering = covering.max_by_key(|(_, other)| other.columns.len());
            if let Some((_, other)) = covering {
                out.push(Redundant {
                    table: table.name.clone(),
                    index: index.name.clone(),
                    columns: index.columns.clone(),
                    covered_by: other.name.clone(),
                });
            }
        }
    }
    out
}

/// Foreign keys whose columns are not the leading columns of any index
/// (counting the new suggestions as indexes).
pub fn missing_fk_indexes(schema: &Schema, suggestions: &[Suggestion]) -> Vec<MissingFkIndex> {
    let mut out: Vec<MissingFkIndex> = Vec::new();
    for table in schema.tables.values() {
        for fk in &table.foreign_keys {
            let indexed = covering_index(table, &fk.columns).is_some()
                || suggestions
                    .iter()
                    .any(|s| s.table == table.name && is_prefix(&fk.columns, &s.columns));
            if indexed {
                continue;
            }
            let taken: Vec<String> = suggestions
                .iter()
                .map(|s| s.name.clone())
                .chain(out.iter().map(|m| m.name.clone()))
                .collect();
            out.push(MissingFkIndex {
                table: table.name.clone(),
                constraint: fk.name.clone(),
                columns: fk.columns.clone(),
                ref_table: fk.ref_table.clone(),
                name: index_name(table, &fk.columns, &taken),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::parse_script;

    const SCHEMA: &str = "
        CREATE TABLE customers (
          id INT PRIMARY KEY,
          email VARCHAR(100) NOT NULL,
          city VARCHAR(50),
          UNIQUE KEY uk_email (email)
        );
        CREATE TABLE orders (
          id INT NOT NULL AUTO_INCREMENT,
          customer_id INT NOT NULL,
          status VARCHAR(20) NOT NULL,
          total DECIMAL(12,2) NOT NULL,
          created_at DATETIME NOT NULL,
          PRIMARY KEY (id),
          KEY idx_status (status),
          KEY idx_status_created (status, created_at),
          KEY idx_status_dup (status),
          CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
        CREATE TABLE order_items (
          order_id INT NOT NULL,
          sku VARCHAR(32) NOT NULL,
          qty INT NOT NULL,
          PRIMARY KEY (order_id, sku),
          FOREIGN KEY (sku) REFERENCES products (sku)
        );";

    fn schema() -> Schema {
        let mut schema = Schema::default();
        for parsed in parse_script(SCHEMA) {
            schema.apply(&parsed.result.expect("schema parses"));
        }
        schema
    }

    fn report(queries: &str) -> Report {
        advise(&schema(), &parse_script(queries), Options::default())
    }

    #[test]
    fn ers_order_and_merging() {
        let r = report(
            "SELECT * FROM orders WHERE customer_id = 7 AND total > 100 ORDER BY created_at DESC;
             SELECT id FROM orders WHERE customer_id = 9;
             SELECT * FROM customers WHERE email = 'an@example.vn';",
        );
        assert_eq!(r.suggestions.len(), 1, "{:#?}", r.suggestions);
        let s = &r.suggestions[0];
        assert_eq!(s.table, "orders");
        assert_eq!(s.columns, ["customer_id", "created_at", "total"]);
        assert_eq!(s.name, "idx_orders_customer_id_created_at_total");
        assert_eq!(s.queries, [1, 2]);
        assert_eq!(s.replaces, None);
        assert_eq!(
            r.queries[2].status,
            QueryStatus::Covered {
                indexes: vec!["customers.uk_email".to_owned()]
            }
        );
        assert!(r.missing_fk_indexes.iter().all(|m| m.table != "orders"));
    }

    #[test]
    fn join_uses_primary_key_and_suggests_filters() {
        let r = report(
            "SELECT o.id FROM customers c JOIN orders o ON o.customer_id = c.id \
             WHERE c.city = 'Huế' AND o.total > 1000",
        );
        let cols: Vec<(&str, Vec<String>)> = r
            .suggestions
            .iter()
            .map(|s| (s.table.as_str(), s.columns.clone()))
            .collect();
        assert_eq!(
            cols,
            [
                ("customers", vec!["city".to_owned()]),
                ("orders", vec!["customer_id".to_owned(), "total".to_owned()]),
            ]
        );
    }

    #[test]
    fn covered_by_existing_composite_index() {
        let r = report("SELECT id FROM orders WHERE status = 'paid' ORDER BY created_at");
        assert!(r.suggestions.is_empty());
        assert_eq!(
            r.queries[0].status,
            QueryStatus::Covered {
                indexes: vec!["orders.idx_status_created".to_owned()]
            }
        );
    }

    #[test]
    fn extends_existing_prefix_index() {
        let r = report("SELECT id FROM orders WHERE status = 'paid' AND total >= 500");
        let s = &r.suggestions[0];
        assert_eq!(s.columns, ["status", "total"]);
        assert_eq!(s.replaces.as_deref(), Some("idx_status"));
    }

    #[test]
    fn redundant_indexes_are_found() {
        let r = redundant_indexes(&schema());
        let names: Vec<(&str, &str)> = r
            .iter()
            .map(|x| (x.index.as_str(), x.covered_by.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("idx_status", "idx_status_created"),
                ("idx_status_dup", "idx_status_created")
            ]
        );
    }

    #[test]
    fn missing_foreign_key_indexes() {
        let r = report("");
        assert_eq!(r.missing_fk_indexes.len(), 2, "{:#?}", r.missing_fk_indexes);
        let orders = &r.missing_fk_indexes[1];
        assert_eq!(orders.table, "orders");
        assert_eq!(orders.constraint.as_deref(), Some("fk_orders_customer"));
        assert_eq!(orders.name, "idx_orders_customer_id");
        let items = &r.missing_fk_indexes[0];
        assert_eq!(items.table, "order_items");
        assert_eq!(items.columns, ["sku"]);
    }

    #[test]
    fn statuses_for_other_statements() {
        let r = report("INSERT INTO orders (id) VALUES (1); SELEC broken; SELECT 1");
        assert_eq!(r.queries[0].status, QueryStatus::Skipped);
        assert!(matches!(
            r.queries[1].status,
            QueryStatus::ParseError { .. }
        ));
        assert_eq!(r.queries[2].status, QueryStatus::NothingToIndex);
    }

    #[test]
    fn long_names_are_shortened() {
        let mut table = Table {
            name: "bang_rat_dai_de_kiem_tra_ten_chi_muc".to_owned(),
            ..Table::default()
        };
        table.columns = vec![
            "cot_thu_nhat_rat_dai".to_owned(),
            "cot_thu_hai_rat_dai".to_owned(),
        ];
        let name = index_name(&table, &table.columns, &[]);
        assert!(name.chars().count() <= 64, "{name}");
        assert!(name.starts_with("idx_bang_rat_dai"));
    }
}
