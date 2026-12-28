//! Table, index and foreign-key model built from `CREATE TABLE`,
//! `CREATE INDEX` and `ALTER TABLE ... ADD ...` statements.

use std::collections::BTreeMap;

use serde::Serialize;
use sqlparser::ast::{
    AlterTableOperation, ColumnOption, CreateTable, Expr, Ident, IndexColumn, ObjectName,
    Statement, TableConstraint,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IndexKind {
    Primary,
    Unique,
    Index,
    Fulltext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Index {
    pub name: String,
    pub columns: Vec<String>,
    pub kind: IndexKind,
}

impl Index {
    /// B-tree indexes usable for lookups and ordering.
    pub fn is_btree(&self) -> bool {
        self.kind != IndexKind::Fulltext
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForeignKey {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    pub indexes: Vec<Index>,
    pub foreign_keys: Vec<ForeignKey>,
}

impl Table {
    pub fn has_column(&self, column: &str) -> bool {
        self.columns.iter().any(|c| c == column)
    }

    pub fn has_index_named(&self, name: &str) -> bool {
        self.indexes
            .iter()
            .any(|i| i.name.eq_ignore_ascii_case(name))
    }

    /// Adds an index; unnamed indexes are named like MariaDB does (after the
    /// first column, with `_2`, `_3`... on collision).
    fn add_index(&mut self, name: Option<String>, columns: Vec<String>, kind: IndexKind) {
        if columns.is_empty() {
            return;
        }
        let name = match (kind, name) {
            (IndexKind::Primary, _) => "PRIMARY".to_owned(),
            (_, Some(name)) => name,
            (_, None) => self.free_name(&columns[0]),
        };
        self.indexes.push(Index {
            name,
            columns,
            kind,
        });
    }

    fn free_name(&self, base: &str) -> String {
        if !self.has_index_named(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base}_{n}"))
            .find(|candidate| !self.has_index_named(candidate))
            .expect("an unused name always exists")
    }

    fn apply_constraint(&mut self, constraint: &TableConstraint) {
        match constraint {
            TableConstraint::PrimaryKey(pk) => {
                self.add_index(None, index_columns(&pk.columns), IndexKind::Primary);
            }
            TableConstraint::Unique(u) => {
                let name = u.index_name.as_ref().or(u.name.as_ref()).map(ident);
                self.add_index(name, index_columns(&u.columns), IndexKind::Unique);
            }
            TableConstraint::Index(ix) => {
                let name = ix.name.as_ref().map(ident);
                self.add_index(name, index_columns(&ix.columns), IndexKind::Index);
            }
            TableConstraint::FulltextOrSpatial(ft) => {
                let name = ft.opt_index_name.as_ref().map(ident);
                self.add_index(name, index_columns(&ft.columns), IndexKind::Fulltext);
            }
            TableConstraint::ForeignKey(fk) => self.foreign_keys.push(ForeignKey {
                name: fk.name.as_ref().or(fk.index_name.as_ref()).map(ident),
                columns: fk.columns.iter().map(ident).collect(),
                ref_table: object_name(&fk.foreign_table),
                ref_columns: fk.referred_columns.iter().map(ident).collect(),
            }),
            _ => {}
        }
    }

    fn from_create(create: &CreateTable) -> Self {
        let mut table = Table {
            name: object_name(&create.name),
            ..Table::default()
        };
        for column in &create.columns {
            let name = ident(&column.name);
            table.columns.push(name.clone());
            for option in &column.options {
                match &option.option {
                    ColumnOption::PrimaryKey(_) => {
                        table.add_index(None, vec![name.clone()], IndexKind::Primary);
                    }
                    ColumnOption::Unique(_) => {
                        table.add_index(None, vec![name.clone()], IndexKind::Unique);
                    }
                    ColumnOption::ForeignKey(fk) => table.foreign_keys.push(ForeignKey {
                        name: option.name.as_ref().map(ident),
                        columns: vec![name.clone()],
                        ref_table: object_name(&fk.foreign_table),
                        ref_columns: fk.referred_columns.iter().map(ident).collect(),
                    }),
                    _ => {}
                }
            }
        }
        for constraint in &create.constraints {
            table.apply_constraint(constraint);
        }
        table
    }
}

/// All tables, keyed by lower-case name.
#[derive(Debug, Clone, Default)]
pub struct Schema {
    pub tables: BTreeMap<String, Table>,
}

impl Schema {
    /// Applies one DDL statement; other statements are ignored.
    /// Returns `false` when the statement alters an unknown table.
    pub fn apply(&mut self, statement: &Statement) -> bool {
        match statement {
            Statement::CreateTable(create) => {
                let table = Table::from_create(create);
                self.tables.insert(table.name.clone(), table);
                true
            }
            Statement::CreateIndex(create) => {
                let Some(table) = self.tables.get_mut(&object_name(&create.table_name)) else {
                    return false;
                };
                let kind = if create.unique {
                    IndexKind::Unique
                } else {
                    IndexKind::Index
                };
                let name = create.name.as_ref().map(object_name);
                table.add_index(name, index_columns(&create.columns), kind);
                true
            }
            Statement::AlterTable(alter) => {
                let Some(table) = self.tables.get_mut(&object_name(&alter.name)) else {
                    return false;
                };
                for operation in &alter.operations {
                    if let AlterTableOperation::AddConstraint { constraint, .. } = operation {
                        table.apply_constraint(constraint);
                    }
                }
                true
            }
            _ => true,
        }
    }

    pub fn table(&self, name: &str) -> Option<&Table> {
        self.tables.get(name)
    }
}

pub fn ident(ident: &Ident) -> String {
    ident.value.to_lowercase()
}

/// Last part of a possibly qualified name (`db.table` → `table`), lower-cased.
pub fn object_name(name: &ObjectName) -> String {
    name.0
        .last()
        .and_then(|part| part.as_ident())
        .map(ident)
        .unwrap_or_default()
}

fn index_columns(columns: &[IndexColumn]) -> Vec<String> {
    columns
        .iter()
        .filter_map(|c| expr_column(&c.column.expr))
        .collect()
}

/// Column name of an index part: `col`, `t.col` or a prefix part `col(20)`.
fn expr_column(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Identifier(id) => Some(ident(id)),
        Expr::CompoundIdentifier(parts) => parts.last().map(ident),
        Expr::Function(function) => Some(object_name(&function.name)),
        _ => None,
    }
}
