# Changelog

All notable changes to this project are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - 2026-12-29

### Added

- Schema model from `CREATE TABLE`, `CREATE INDEX` and `ALTER TABLE … ADD`
  (mysqldump files supported; unparsable statements are reported and skipped).
- Column usage analysis of `SELECT`/`UPDATE`/`DELETE` with aliases, joins and
  subqueries: equality, range, ORDER BY, GROUP BY, join keys.
- Composite index suggestions in ERS order, merged across queries, with
  coverage detection (existing prefix index, unique/primary key lookup) and
  `DROP INDEX`/`ADD INDEX` when extending an existing index.
- Redundant index and unindexed foreign key detection.
- Notes for functions on columns, leading-wildcard `LIKE`, `OR`, unknown columns.
- Text (Vietnamese/English), JSON and SQL output; `--fail-on-suggestions`.
- Release binaries for Linux (musl), macOS and Windows with SHA256SUMS.

[Unreleased]: https://github.com/thanhan92f1/mariadb-index-advisor-vi/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/thanhan92f1/mariadb-index-advisor-vi/releases/tag/v0.1.0
