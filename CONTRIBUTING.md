# Contributing

Thanks for your interest in improving mariadb-index-advisor-vi!

* Open an issue first for larger changes (new heuristics especially), with an
  example schema, query and the `EXPLAIN` that shows the benefit.
* Every behaviour change needs a test (`src/*` unit tests or `tests/cli.rs`).
* Run `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings` and
  `cargo test` before opening a pull request.
* Keep Vietnamese and English texts in sync (`README*.md`, `src/render.rs`).
* Update `CHANGELOG.md` under `[Unreleased]` for user-visible changes.
