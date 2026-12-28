//! End-to-end tests of the binary on `tests/fixtures`.

use std::process::{Command, Output};

use serde_json::{json, Value};

const SCHEMA: &str = "tests/fixtures/shop-schema.sql";
const QUERIES: &str = "tests/fixtures/queries.sql";

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mariadb-index-advisor-vi"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run binary")
}

fn stdout(args: &[&str]) -> String {
    let output = run(args);
    assert!(
        output.status.success(),
        "exit {:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8")
}

fn report() -> Value {
    serde_json::from_str(&stdout(&["--schema", SCHEMA, QUERIES, "--format", "json"])).expect("json")
}

#[test]
fn suggestions_for_the_shop_workload() {
    let r = report();
    assert_eq!(r["tables"], 4);
    let got: Vec<(String, Value, Value)> = r["suggestions"]
        .as_array()
        .expect("array")
        .iter()
        .map(|s| {
            (
                s["name"].as_str().expect("name").to_owned(),
                s["columns"].clone(),
                s["queries"].clone(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "idx_customers_province".to_owned(),
                json!(["province"]),
                json!([5])
            ),
            (
                "idx_orders_customer_id_created_at".to_owned(),
                json!(["customer_id", "created_at"]),
                json!([1])
            ),
            (
                "idx_orders_customer_id_status".to_owned(),
                json!(["customer_id", "status"]),
                json!([2, 5])
            ),
            (
                "idx_products_category_id_price".to_owned(),
                json!(["category_id", "price"]),
                json!([4])
            ),
        ]
    );
}

#[test]
fn query_statuses_and_notes() {
    let r = report();
    let q = r["queries"].as_array().expect("array");
    assert_eq!(q.len(), 8);
    assert_eq!(q[2]["status"], "covered");
    assert_eq!(q[2]["indexes"], json!(["orders.idx_status_created"]));
    assert_eq!(q[5]["status"], "nothing_to_index");
    assert_eq!(q[5]["notes"], json!(["function_on_column:created_at"]));
    assert_eq!(q[6]["indexes"], json!(["customers.uk_email"]));
    assert_eq!(q[7]["status"], "covered");
}

#[test]
fn schema_audit() {
    let r = report();
    assert_eq!(
        r["redundant"],
        json!([{
            "table": "orders",
            "index": "idx_status",
            "columns": ["status"],
            "covered_by": "idx_status_created"
        }])
    );
    let fk = r["missing_fk_indexes"].as_array().expect("array");
    assert_eq!(fk.len(), 1, "{fk:?}");
    assert_eq!(fk[0]["table"], "order_items");
    assert_eq!(fk[0]["constraint"], "fk_items_product");
    assert_eq!(fk[0]["name"], "idx_order_items_sku");
}

#[test]
fn vietnamese_and_english_text() {
    let vi = stdout(&["--schema", SCHEMA, QUERIES]);
    assert!(vi.contains("Đã phân tích 4 bảng, 8 câu lệnh."), "{vi}");
    assert!(
        vi.contains("Lý do: so sánh bằng trên category_id; sắp xếp/gom nhóm theo price."),
        "{vi}"
    );
    assert!(vi.contains("không dùng được chỉ mục"), "{vi}");
    assert!(vi.contains(
        "ALTER TABLE `products` ADD INDEX `idx_products_category_id_price` (`category_id`, `price`), ALGORITHM=INPLACE, LOCK=NONE;"
    ));
    let en = stdout(&["--schema", SCHEMA, QUERIES, "--lang", "en"]);
    assert!(en.contains("Analysed 4 tables, 8 statements."), "{en}");
    assert!(
        en.contains("orders.idx_status (status) is covered by idx_status_created"),
        "{en}"
    );
}

#[test]
fn sql_output_comments_out_drops() {
    let sql = stdout(&[
        "--schema", SCHEMA, QUERIES, "--format", "sql", "--lang", "en",
    ]);
    assert!(
        sql.contains("\n-- ALTER TABLE `orders` DROP INDEX `idx_status`;\n"),
        "{sql}"
    );
    assert!(
        sql.contains("\nALTER TABLE `order_items` ADD INDEX `idx_order_items_sku` (`sku`)"),
        "{sql}"
    );
}

#[test]
fn fail_on_suggestions_and_errors() {
    let found = run(&["--schema", SCHEMA, QUERIES, "--fail-on-suggestions"]);
    assert_eq!(found.status.code(), Some(1));
    let missing = run(&["--schema", "tests/fixtures/khong-co.sql"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).starts_with("lỗi: "));
    let narrow = report_with(&["--max-columns", "1"]);
    assert!(narrow["suggestions"]
        .as_array()
        .expect("array")
        .iter()
        .all(|s| s["columns"].as_array().map(Vec::len) == Some(1)));
}

fn report_with(extra: &[&str]) -> Value {
    let mut args = vec!["--schema", SCHEMA, QUERIES, "--format", "json"];
    args.extend_from_slice(extra);
    serde_json::from_str(&stdout(&args)).expect("json")
}
