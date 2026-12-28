> **English** | [Tiếng Việt](README.vi.md)

# mariadb-index-advisor-vi

[![CI](https://github.com/thanhan92f1/mariadb-index-advisor-vi/actions/workflows/ci.yml/badge.svg)](https://github.com/thanhan92f1/mariadb-index-advisor-vi/actions/workflows/ci.yml)

> An independent personal project. Not an official product of, and not endorsed by,
> the MariaDB Foundation or MariaDB plc. MariaDB is a trademark of MariaDB plc / MariaDB Foundation.

An **offline** index advisor for MariaDB (and MySQL). Give it your schema DDL
(`CREATE TABLE …`, e.g. from `mariadb-dump --no-data`) and the queries your
application runs; it never connects to a server. It:

* parses SQL with [`sqlparser`](https://crates.io/crates/sqlparser) (MySQL
  dialect) and finds, per table, the columns used for **equality**, **range**,
  **ORDER BY**, **GROUP BY** and **joins**;
* proposes composite indexes in **ERS order** (Equality, Sort, Range), merges
  suggestions that are prefixes of each other and tells you when an existing
  index (or a unique/primary key lookup) already serves the query;
* detects **redundant indexes** (a non-unique index that is a left prefix of
  another index) and **foreign keys without an index**;
* warns about patterns no index can fix: a function on a column
  (`DATE(created_at) = …`), `LIKE '%…'`, `OR` conditions, unknown columns;
* prints reasons in **Vietnamese** (default) or **English**, as text, JSON or
  ready-to-review SQL (`ALTER TABLE … ADD INDEX …, ALGORITHM=INPLACE, LOCK=NONE`).

## Install

Download a binary from the
[releases page](https://github.com/thanhan92f1/mariadb-index-advisor-vi/releases)
(check `SHA256SUMS`), or build with Rust 1.82+:

```sh
cargo install --git https://github.com/thanhan92f1/mariadb-index-advisor-vi --tag v0.1.0
```

## Quick start

```sh
mariadb-dump --no-data shop > schema.sql          # or your migration files
mariadb-index-advisor-vi --schema schema.sql queries.sql --lang en
```

With the samples in `tests/fixtures/`:

```console
$ mariadb-index-advisor-vi --schema tests/fixtures/shop-schema.sql tests/fixtures/queries.sql --lang en
Analysed 4 tables, 8 statements.

Index suggestions (4)
=====================
…
4. products (category_id, price): idx_products_category_id_price
   Why: equality on category_id; sort/group by price.
   Helps statements: #4
   ALTER TABLE `products` ADD INDEX `idx_products_category_id_price` (`category_id`, `price`), ALGORITHM=INPLACE, LOCK=NONE;

Redundant indexes (1)
=====================
1. orders.idx_status (status) is covered by idx_status_created.
   ALTER TABLE `orders` DROP INDEX `idx_status`;
…
```

## Usage

```text
mariadb-index-advisor-vi --schema <FILE>... [QUERIES]...

  -s, --schema <FILE>        schema DDL (CREATE TABLE / CREATE INDEX / ALTER TABLE … ADD), repeatable
  QUERIES                    files with statements separated by ';' ("-" = stdin)
  -f, --format <FMT>         text (default) | json | sql
      --lang <vi|en>         language of explanations (default vi)
      --max-columns <N>      max columns per suggested index, 1-16 (default 5)
      --fail-on-suggestions  exit 1 if anything is suggested (for CI)
```

Exit codes: 0 success, 1 findings with `--fail-on-suggestions`, 2 error.
Statements that cannot be parsed are reported per statement and do not stop
the analysis; non-DDL statements in dump files (`SET`, `LOCK TABLES`, `INSERT`)
are ignored.

### How suggestions are built

For each table reference in each `SELECT`, `UPDATE` or `DELETE` (subqueries
included):

1. equality columns (`=`, `<=>`, `IN (…)`, `IS NULL`) in order of appearance;
2. then the `ORDER BY` columns (or `GROUP BY` when there is no `ORDER BY`) if
   they all belong to that table;
3. then **one** range column (`<`, `>`, `BETWEEN`, `LIKE 'prefix%'`), because an
   index cannot be used past the first range.

Joined tables also get a candidate starting with the join keys (for when they
are the inner table of a nested-loop join). Candidates that an existing index
already starts with, or that bind a whole primary/unique key, are reported as
covered. A suggestion whose leading columns equal an existing non-unique index
is written as `DROP INDEX old, ADD INDEX new`.

These are heuristics: always confirm with `EXPLAIN` / `ANALYZE FORMAT=JSON` on
realistic data and remember that every index slows down writes.

## Development

```sh
cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test
```

CI also loads the sample schema into MariaDB 10.11, 11.4 and 11.8, applies the
generated SQL and checks that the expected indexes exist.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT) at your option.
