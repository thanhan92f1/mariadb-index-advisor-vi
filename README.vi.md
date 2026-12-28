> [English](README.md) | **Tiếng Việt**

# mariadb-index-advisor-vi

[![CI](https://github.com/thanhan92f1/mariadb-index-advisor-vi/actions/workflows/ci.yml/badge.svg)](https://github.com/thanhan92f1/mariadb-index-advisor-vi/actions/workflows/ci.yml)

> Dự án cá nhân độc lập. Không phải sản phẩm chính thức của, và không được
> MariaDB Foundation hay MariaDB plc bảo trợ. MariaDB là nhãn hiệu của MariaDB plc / MariaDB Foundation.

Công cụ **gợi ý chỉ mục (index) chạy offline** cho MariaDB (và MySQL). Bạn đưa
vào DDL của schema (`CREATE TABLE …`, ví dụ lấy từ `mariadb-dump --no-data`) và
các câu truy vấn mà ứng dụng chạy; công cụ không bao giờ kết nối tới máy chủ. Nó sẽ:

* phân tích SQL bằng [`sqlparser`](https://crates.io/crates/sqlparser) (dialect
  MySQL) và tìm, theo từng bảng, các cột dùng để **so sánh bằng**, **so sánh
  khoảng**, **ORDER BY**, **GROUP BY** và **JOIN**;
* đề xuất chỉ mục ghép theo **thứ tự ERS** (Equality – Sort – Range: so sánh bằng,
  sắp xếp, khoảng), gộp các đề xuất là tiền tố của nhau và cho biết khi nào một
  chỉ mục sẵn có (hoặc tra cứu theo khoá chính/unique) đã đáp ứng truy vấn;
* phát hiện **chỉ mục thừa** (chỉ mục thường là tiền tố bên trái của chỉ mục
  khác) và **khoá ngoại chưa có chỉ mục**;
* cảnh báo các mẫu mà chỉ mục không cứu được: hàm bọc cột
  (`DATE(created_at) = …`), `LIKE '%…'`, điều kiện `OR`, cột không tồn tại;
* giải thích bằng **tiếng Việt** (mặc định) hoặc **tiếng Anh**, xuất dạng văn
  bản, JSON hoặc SQL để rà soát (`ALTER TABLE … ADD INDEX …, ALGORITHM=INPLACE, LOCK=NONE`).

## Cài đặt

Tải bản dựng sẵn ở [trang releases](https://github.com/thanhan92f1/mariadb-index-advisor-vi/releases)
(kiểm tra `SHA256SUMS`) hoặc build bằng Rust 1.82+:

```sh
cargo install --git https://github.com/thanhan92f1/mariadb-index-advisor-vi --tag v0.1.0
```

## Bắt đầu nhanh

```sh
mariadb-dump --no-data shop > schema.sql          # hoặc dùng các file migration
mariadb-index-advisor-vi --schema schema.sql queries.sql
```

Với dữ liệu mẫu trong `tests/fixtures/` (một cửa hàng online nhỏ):

```console
$ mariadb-index-advisor-vi --schema tests/fixtures/shop-schema.sql tests/fixtures/queries.sql
Đã phân tích 4 bảng, 8 câu lệnh.

Đề xuất chỉ mục (4)
===================
…
4. products (category_id, price): idx_products_category_id_price
   Lý do: so sánh bằng trên category_id; sắp xếp/gom nhóm theo price.
   Có lợi cho câu lệnh: #4
   ALTER TABLE `products` ADD INDEX `idx_products_category_id_price` (`category_id`, `price`), ALGORITHM=INPLACE, LOCK=NONE;

Chỉ mục thừa (1)
================
1. orders.idx_status (status) bị bao bởi idx_status_created.
   ALTER TABLE `orders` DROP INDEX `idx_status`;
…
Từng câu lệnh (8)
…
#6 SELECT id FROM orders WHERE DATE(created_at) = '2026-12-28'
   → không có cột nào cần chỉ mục
   ! cột created_at bị bọc trong hàm/biểu thức nên không dùng được chỉ mục; …
```

### Ví dụ thường dùng

```sh
# Xuất file SQL để review rồi chạy trên môi trường staging
mariadb-index-advisor-vi --schema schema.sql queries.sql --format sql > de-xuat-index.sql

# Lấy truy vấn từ slow log đã tổng hợp (mỗi câu kết thúc bằng ;) qua stdin
cat cac-truy-van.sql | mariadb-index-advisor-vi --schema schema.sql -

# Dùng trong CI: báo lỗi nếu migration mới tạo khoá ngoại mà không có chỉ mục
mariadb-index-advisor-vi --schema migrations/*.sql --fail-on-suggestions
```

## Cách dùng

```text
mariadb-index-advisor-vi --schema <FILE>... [QUERIES]...

  -s, --schema <FILE>        DDL của schema (CREATE TABLE / CREATE INDEX / ALTER TABLE … ADD), dùng nhiều lần được
  QUERIES                    file chứa các câu lệnh cách nhau bởi ';' ("-" = stdin)
  -f, --format <FMT>         text (mặc định) | json | sql
      --lang <vi|en>         ngôn ngữ giải thích (mặc định vi)
      --max-columns <N>      số cột tối đa của một chỉ mục đề xuất, 1-16 (mặc định 5)
      --fail-on-suggestions  thoát với mã 1 nếu có đề xuất (dùng trong CI)
```

Mã thoát: 0 thành công, 1 có phát hiện (khi bật `--fail-on-suggestions`), 2 lỗi.
Câu lệnh không phân tích được sẽ được báo riêng và không làm dừng cả quá trình;
các câu không phải DDL trong file dump (`SET`, `LOCK TABLES`, `INSERT`) được bỏ qua.

### Cách tạo đề xuất

Với mỗi bảng xuất hiện trong mỗi câu `SELECT`, `UPDATE` hoặc `DELETE` (kể cả
truy vấn con):

1. các cột so sánh bằng (`=`, `<=>`, `IN (…)`, `IS NULL`) theo thứ tự xuất hiện;
2. tiếp theo là các cột `ORDER BY` (hoặc `GROUP BY` nếu không có `ORDER BY`) nếu
   tất cả đều thuộc bảng đó;
3. cuối cùng là **một** cột so sánh khoảng (`<`, `>`, `BETWEEN`, `LIKE 'tiền tố%'`),
   vì chỉ mục không dùng tiếp được các cột phía sau một điều kiện khoảng.

Bảng được JOIN có thêm một ứng viên bắt đầu bằng cột nối (dùng khi nó là bảng
bên trong của nested-loop join). Ứng viên mà một chỉ mục có sẵn đã bắt đầu bằng
đúng các cột đó, hoặc đã khớp trọn một khoá chính/unique, được báo là "đã có chỉ
mục phù hợp". Nếu chỉ mục cũ là tiền tố của chỉ mục mới, câu lệnh sinh ra sẽ là
`DROP INDEX cũ, ADD INDEX mới`.

Đây là các quy tắc kinh nghiệm: luôn kiểm chứng bằng `EXPLAIN` /
`ANALYZE FORMAT=JSON` trên dữ liệu thực tế, và nhớ rằng mỗi chỉ mục đều làm
chậm thao tác ghi.

## Phát triển

```sh
cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test
```

CI còn nạp schema mẫu vào MariaDB 10.11, 11.4 và 11.8, chạy file SQL sinh ra và
kiểm tra các chỉ mục mong đợi đã được tạo.

## Giấy phép

Phát hành theo [Apache License 2.0](LICENSE-APACHE) hoặc [MIT](LICENSE-MIT), tuỳ bạn chọn.
