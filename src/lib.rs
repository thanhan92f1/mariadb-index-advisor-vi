//! Offline index advisor for MariaDB/MySQL.
//!
//! ```
//! use mariadb_index_advisor_vi::{advise, schema::Schema, sql::parse_script};
//!
//! let mut schema = Schema::default();
//! for parsed in parse_script("CREATE TABLE t (id INT PRIMARY KEY, a INT, b DATETIME)") {
//!     schema.apply(&parsed.result.unwrap());
//! }
//! let queries = parse_script("SELECT * FROM t WHERE a = 1 ORDER BY b");
//! let report = advise::advise(&schema, &queries, advise::Options::default());
//! assert_eq!(report.suggestions[0].columns, ["a", "b"]);
//! ```

pub mod advise;
pub mod analyze;
pub mod render;
pub mod schema;
pub mod sql;
