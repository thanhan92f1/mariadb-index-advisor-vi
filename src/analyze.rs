//! Extracts, per table reference, which columns a statement filters on by
//! equality or by range, and which it sorts or groups by.

use std::ops::ControlFlow;

use sqlparser::ast::{
    visit_expressions, BinaryOperator, Delete, Expr, FromTable, GroupByExpr, InTarget,
    JoinConstraint, JoinOperator, OrderByExpr, OrderByKind, Query, Select, SetExpr, Statement,
    TableFactor, TableWithJoins, Update, Value,
};

use crate::schema::{ident, object_name, Schema};

/// Column usage of one table reference in one statement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableUsage {
    pub table: String,
    /// Columns compared by equality with another table (join keys).
    pub join: Vec<String>,
    pub equality: Vec<String>,
    pub range: Vec<String>,
    pub sort: Vec<String>,
    pub group: Vec<String>,
}

impl TableUsage {
    pub fn is_empty(&self) -> bool {
        self.join.is_empty()
            && self.equality.is_empty()
            && self.range.is_empty()
            && self.sort.is_empty()
            && self.group.is_empty()
    }
}

/// Something in a statement that prevents or limits index use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// A function or expression is applied to the column.
    FunctionOnColumn(String),
    /// `LIKE '%...'`: a leading wildcard cannot use a B-tree index.
    LeadingWildcard(String),
    /// `OR` between conditions: only index merge or a rewrite helps.
    OrCondition,
    /// The table is not in the schema.
    UnknownTable(String),
    /// The column is not in the table.
    UnknownColumn(String, String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Analysis {
    pub usages: Vec<TableUsage>,
    pub notes: Vec<Note>,
}

/// Analyses `SELECT`, `UPDATE` and `DELETE`; other statements yield `None`.
pub fn analyze(statement: &Statement, schema: &Schema) -> Option<Analysis> {
    let mut ctx = Ctx {
        schema,
        out: Analysis::default(),
    };
    match statement {
        Statement::Query(query) => ctx.query(query),
        Statement::Update(update) => ctx.update(update),
        Statement::Delete(delete) => ctx.delete(delete),
        _ => return None,
    }
    let mut out = ctx.out;
    out.usages.retain(|u| !u.is_empty());
    out.notes.dedup();
    Some(out)
}

/// A table reference visible in the current `SELECT`: alias (or name) and table.
#[derive(Debug, Clone)]
struct Scoped {
    alias: String,
    usage: TableUsage,
}

struct Ctx<'a> {
    schema: &'a Schema,
    out: Analysis,
}

enum Operand {
    Column(usize, String),
    Constant,
    Other,
}

impl Ctx<'_> {
    fn query(&mut self, query: &Query) {
        let order_by = match query.order_by.as_ref().map(|o| &o.kind) {
            Some(OrderByKind::Expressions(exprs)) => exprs.as_slice(),
            _ => &[],
        };
        self.set_expr(&query.body, order_by);
    }

    fn set_expr(&mut self, body: &SetExpr, order_by: &[OrderByExpr]) {
        match body {
            SetExpr::Select(select) => self.select(select, order_by),
            SetExpr::Query(query) => self.query(query),
            SetExpr::SetOperation { left, right, .. } => {
                self.set_expr(left, &[]);
                self.set_expr(right, &[]);
            }
            _ => {}
        }
    }

    fn select(&mut self, select: &Select, order_by: &[OrderByExpr]) {
        let mut scope = Vec::new();
        let mut conditions = Vec::new();
        for from in &select.from {
            self.collect_from(from, &mut scope, &mut conditions);
        }
        conditions.extend(select.selection.iter());
        let group: Vec<&Expr> = match &select.group_by {
            GroupByExpr::Expressions(exprs, _) => exprs.iter().collect(),
            GroupByExpr::All(_) => Vec::new(),
        };
        self.finish_scope(scope, &conditions, order_by, &group);
    }

    fn update(&mut self, update: &Update) {
        let mut scope = Vec::new();
        let mut conditions = Vec::new();
        self.collect_from(&update.table, &mut scope, &mut conditions);
        conditions.extend(update.selection.iter());
        self.finish_scope(scope, &conditions, &update.order_by, &[]);
    }

    fn delete(&mut self, delete: &Delete) {
        let mut scope = Vec::new();
        let mut conditions = Vec::new();
        let tables = match &delete.from {
            FromTable::WithFromKeyword(tables) | FromTable::WithoutKeyword(tables) => tables,
        };
        for from in tables {
            self.collect_from(from, &mut scope, &mut conditions);
        }
        conditions.extend(delete.selection.iter());
        self.finish_scope(scope, &conditions, &delete.order_by, &[]);
    }

    fn finish_scope(
        &mut self,
        mut scope: Vec<Scoped>,
        conditions: &[&Expr],
        order_by: &[OrderByExpr],
        group: &[&Expr],
    ) {
        for condition in conditions {
            self.condition(condition, &mut scope);
        }
        let order: Vec<&Expr> = order_by.iter().map(|o| &o.expr).collect();
        self.assign_sort(&order, &mut scope, |u| &mut u.sort);
        self.assign_sort(group, &mut scope, |u| &mut u.group);
        self.out.usages.extend(scope.into_iter().map(|s| s.usage));
    }

    fn collect_from<'q>(
        &mut self,
        from: &'q TableWithJoins,
        scope: &mut Vec<Scoped>,
        conditions: &mut Vec<&'q Expr>,
    ) {
        self.table_factor(&from.relation, scope);
        for join in &from.joins {
            self.table_factor(&join.relation, scope);
            if let Some(JoinConstraint::On(expr)) = join_constraint(&join.join_operator) {
                conditions.push(expr);
            }
        }
    }

    fn table_factor(&mut self, factor: &TableFactor, scope: &mut Vec<Scoped>) {
        match factor {
            TableFactor::Table { name, alias, .. } => {
                let table = object_name(name);
                if self.schema.table(&table).is_none() {
                    self.out.notes.push(Note::UnknownTable(table.clone()));
                }
                scope.push(Scoped {
                    alias: alias
                        .as_ref()
                        .map_or_else(|| table.clone(), |a| ident(&a.name)),
                    usage: TableUsage {
                        table,
                        ..TableUsage::default()
                    },
                });
            }
            TableFactor::Derived { subquery, .. } => self.query(subquery),
            TableFactor::NestedJoin {
                table_with_joins, ..
            } => {
                let mut nested_conditions = Vec::new();
                self.collect_from(table_with_joins, scope, &mut nested_conditions);
                for condition in nested_conditions {
                    self.condition(condition, scope);
                }
            }
            _ => {}
        }
    }

    /// Classifies one condition (splitting `AND`) into equality or range usage.
    fn condition(&mut self, expr: &Expr, scope: &mut [Scoped]) {
        match expr {
            Expr::Nested(inner) => self.condition(inner, scope),
            Expr::BinaryOp {
                left,
                op: BinaryOperator::And,
                right,
            } => {
                self.condition(left, scope);
                self.condition(right, scope);
            }
            Expr::BinaryOp {
                op: BinaryOperator::Or,
                ..
            } => self.out.notes.push(Note::OrCondition),
            Expr::BinaryOp { left, op, right } => self.comparison(left, op, right, scope),
            Expr::IsNull(inner) => self.mark(inner, scope, Kind::Equality),
            Expr::In {
                expr,
                target,
                negated: false,
                ..
            } => {
                if let InTarget::Subquery(query) = target {
                    self.query(query);
                }
                self.mark(expr, scope, Kind::Equality);
            }
            Expr::Between {
                expr,
                negated: false,
                low,
                high,
                ..
            } if is_constant(low) && is_constant(high) => self.mark(expr, scope, Kind::Range),
            Expr::Like {
                negated: false,
                expr,
                pattern,
                ..
            } => self.like(expr, pattern, scope),
            Expr::Exists { subquery, .. } => self.query(subquery),
            _ => {}
        }
    }

    fn comparison(&mut self, left: &Expr, op: &BinaryOperator, right: &Expr, scope: &mut [Scoped]) {
        let kind = match op {
            BinaryOperator::Eq | BinaryOperator::Spaceship => Kind::Equality,
            BinaryOperator::Lt
            | BinaryOperator::LtEq
            | BinaryOperator::Gt
            | BinaryOperator::GtEq => Kind::Range,
            _ => return,
        };
        let l = self.operand(left, scope);
        let r = self.operand(right, scope);
        match (l, r) {
            (Operand::Column(t, c), Operand::Constant)
            | (Operand::Constant, Operand::Column(t, c)) => {
                push_unique(kind.list(&mut scope[t].usage), c);
            }
            // Join condition: each side can be looked up by the other.
            (Operand::Column(t1, c1), Operand::Column(t2, c2))
                if t1 != t2 && kind == Kind::Equality =>
            {
                push_unique(&mut scope[t1].usage.join, c1);
                push_unique(&mut scope[t2].usage.join, c2);
            }
            (Operand::Other, Operand::Constant) => self.function_note(left, scope),
            (Operand::Constant, Operand::Other) => self.function_note(right, scope),
            _ => {}
        }
    }

    fn like(&mut self, expr: &Expr, pattern: &Expr, scope: &mut [Scoped]) {
        let Expr::Value(value) = pattern else { return };
        let (Value::SingleQuotedString(text) | Value::DoubleQuotedString(text)) = &value.value
        else {
            return;
        };
        if text.starts_with(['%', '_']) {
            if let Some((_, column)) = self.column(expr, scope) {
                self.out.notes.push(Note::LeadingWildcard(column));
            }
        } else {
            self.mark(expr, scope, Kind::Range);
        }
    }

    fn function_note(&mut self, expr: &Expr, scope: &[Scoped]) {
        let mut column = None;
        for candidate in columns_in(expr) {
            if let Some((_, name)) = self.column(&candidate, scope) {
                column = Some(name);
                break;
            }
        }
        if let Some(column) = column {
            self.out.notes.push(Note::FunctionOnColumn(column));
        }
    }

    fn mark(&mut self, expr: &Expr, scope: &mut [Scoped], kind: Kind) {
        if let Some((t, column)) = self.column(expr, scope) {
            push_unique(kind.list(&mut scope[t].usage), column);
        } else if !is_constant(expr) {
            self.function_note(expr, scope);
        }
    }

    fn operand(&mut self, expr: &Expr, scope: &[Scoped]) -> Operand {
        if let Some((t, column)) = self.column(expr, scope) {
            Operand::Column(t, column)
        } else if is_constant(expr) {
            Operand::Constant
        } else {
            Operand::Other
        }
    }

    /// Sort/group columns count only when they all belong to one table.
    fn assign_sort(
        &mut self,
        exprs: &[&Expr],
        scope: &mut [Scoped],
        list: fn(&mut TableUsage) -> &mut Vec<String>,
    ) {
        let resolved: Option<Vec<(usize, String)>> =
            exprs.iter().map(|e| self.column(e, scope)).collect();
        let Some(resolved) = resolved else { return };
        let Some(&(first, _)) = resolved.first() else {
            return;
        };
        if resolved.iter().all(|(t, _)| *t == first) {
            for (_, column) in resolved {
                push_unique(list(&mut scope[first].usage), column);
            }
        }
    }

    /// Resolves a column reference to (scope index, column name).
    fn column(&mut self, expr: &Expr, scope: &[Scoped]) -> Option<(usize, String)> {
        let (qualifier, column) = match expr {
            Expr::Identifier(id) => (None, ident(id)),
            Expr::CompoundIdentifier(parts) if parts.len() >= 2 => (
                Some(ident(&parts[parts.len() - 2])),
                ident(&parts[parts.len() - 1]),
            ),
            Expr::Nested(inner) => return self.column(inner, scope),
            _ => return None,
        };
        let index = match qualifier {
            Some(q) => scope
                .iter()
                .position(|s| s.alias == q || s.usage.table == q)?,
            None => self.unqualified(&column, scope)?,
        };
        let schema = self.schema;
        let table = &scope[index].usage.table;
        if let Some(t) = schema.table(table) {
            if !t.has_column(&column) {
                let note = Note::UnknownColumn(table.clone(), column);
                if !self.out.notes.contains(&note) {
                    self.out.notes.push(note);
                }
                return None;
            }
        }
        Some((index, column))
    }

    fn unqualified(&self, column: &str, scope: &[Scoped]) -> Option<usize> {
        if scope.len() == 1 {
            return Some(0);
        }
        let mut owners = scope.iter().enumerate().filter(|(_, s)| {
            self.schema
                .table(&s.usage.table)
                .is_some_and(|t| t.has_column(column))
        });
        let (index, _) = owners.next()?;
        owners.next().is_none().then_some(index)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Equality,
    Range,
}

impl Kind {
    fn list(self, usage: &mut TableUsage) -> &mut Vec<String> {
        match self {
            Kind::Equality => &mut usage.equality,
            Kind::Range => &mut usage.range,
        }
    }
}

fn join_constraint(operator: &JoinOperator) -> Option<&JoinConstraint> {
    match operator {
        JoinOperator::Join(c)
        | JoinOperator::Inner(c)
        | JoinOperator::Left(c)
        | JoinOperator::LeftOuter(c)
        | JoinOperator::Right(c)
        | JoinOperator::RightOuter(c)
        | JoinOperator::StraightJoin(c) => Some(c),
        _ => None,
    }
}

fn push_unique(list: &mut Vec<String>, column: String) {
    if !list.contains(&column) {
        list.push(column);
    }
}

/// Column references inside an expression (including nested functions).
fn columns_in(expr: &Expr) -> Vec<Expr> {
    let mut found = Vec::new();
    let _ = visit_expressions(expr, |e| {
        if matches!(e, Expr::Identifier(_) | Expr::CompoundIdentifier(_)) {
            found.push(e.clone());
        }
        ControlFlow::<()>::Continue(())
    });
    found
}

/// An expression without column references: literals, placeholders, `NOW()`...
fn is_constant(expr: &Expr) -> bool {
    !matches!(expr, Expr::Subquery(_)) && columns_in(expr).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::parse_script;

    const SCHEMA: &str = "
        CREATE TABLE customers (id INT PRIMARY KEY, email VARCHAR(100), city VARCHAR(50));
        CREATE TABLE orders (id INT PRIMARY KEY, customer_id INT, status VARCHAR(20),
                             total DECIMAL(12,2), created_at DATETIME);";

    fn schema() -> Schema {
        let mut schema = Schema::default();
        for parsed in parse_script(SCHEMA) {
            schema.apply(&parsed.result.expect("schema parses"));
        }
        schema
    }

    fn run(sql: &str) -> Analysis {
        let statement = parse_script(sql).remove(0).result.expect("query parses");
        analyze(&statement, &schema()).expect("analysable statement")
    }

    fn usage<'a>(analysis: &'a Analysis, table: &str) -> &'a TableUsage {
        analysis
            .usages
            .iter()
            .find(|u| u.table == table)
            .expect("usage for table")
    }

    #[test]
    fn equality_range_and_sort() {
        let a = run(
            "SELECT * FROM orders WHERE customer_id = ? AND status IN ('paid', 'shipped') \
             AND total > 100 ORDER BY created_at DESC",
        );
        let o = usage(&a, "orders");
        assert_eq!(o.equality, ["customer_id", "status"]);
        assert_eq!(o.range, ["total"]);
        assert_eq!(o.sort, ["created_at"]);
        assert!(a.notes.is_empty(), "{:?}", a.notes);
    }

    #[test]
    fn joins_with_aliases() {
        let a = run(
            "SELECT o.id FROM orders o JOIN customers c ON c.id = o.customer_id \
             WHERE c.city = 'Hà Nội' AND o.created_at >= NOW() - INTERVAL 7 DAY",
        );
        let c = usage(&a, "customers");
        assert_eq!(c.join, ["id"]);
        assert_eq!(c.equality, ["city"]);
        let o = usage(&a, "orders");
        assert_eq!(o.join, ["customer_id"]);
        assert!(o.equality.is_empty());
        assert_eq!(o.range, ["created_at"]);
    }

    #[test]
    fn notes_for_unusable_conditions() {
        let a = run("SELECT id FROM customers WHERE email LIKE '%@example.vn' \
             OR city = 'Huế'");
        assert_eq!(a.notes, [Note::OrCondition]);
        let b = run("SELECT id FROM customers WHERE email LIKE '%@example.vn'");
        assert_eq!(b.notes, [Note::LeadingWildcard("email".to_owned())]);
        let c = run("SELECT id FROM orders WHERE DATE(created_at) = '2026-12-28'");
        assert_eq!(c.notes, [Note::FunctionOnColumn("created_at".to_owned())]);
        let d = run("SELECT id FROM orders WHERE missing = 1");
        assert_eq!(
            d.notes,
            [Note::UnknownColumn(
                "orders".to_owned(),
                "missing".to_owned()
            )]
        );
    }

    #[test]
    fn like_prefix_is_a_range_and_group_by_is_recorded() {
        let a = run("SELECT city, COUNT(*) FROM customers WHERE email LIKE 'an%' GROUP BY city");
        let c = usage(&a, "customers");
        assert_eq!(c.range, ["email"]);
        assert_eq!(c.group, ["city"]);
    }

    #[test]
    fn update_delete_and_subqueries() {
        let u = run("UPDATE orders SET status = 'cancelled' WHERE customer_id = 7 AND created_at < '2026-01-01'");
        assert_eq!(usage(&u, "orders").equality, ["customer_id"]);
        let d = run("DELETE FROM orders WHERE status = 'draft' ORDER BY created_at LIMIT 100");
        assert_eq!(usage(&d, "orders").sort, ["created_at"]);
        let s = run(
            "SELECT * FROM customers WHERE id IN (SELECT customer_id FROM orders WHERE total > 500)",
        );
        assert_eq!(usage(&s, "orders").range, ["total"]);
        assert_eq!(usage(&s, "customers").equality, ["id"]);
    }

    #[test]
    fn other_statements_are_skipped() {
        let statement = parse_script("INSERT INTO orders (id) VALUES (1)")
            .remove(0)
            .result
            .expect("parses");
        assert!(analyze(&statement, &schema()).is_none());
    }
}
