-- 1. Order history of a customer, newest first
SELECT id, status, total FROM orders
WHERE customer_id = 1024 AND created_at >= '2026-12-01'
ORDER BY created_at DESC LIMIT 20;

-- 2. Same access path with a different customer
SELECT COUNT(*) FROM orders WHERE customer_id = 2048;

-- 3. Already served by idx_status_created
SELECT id FROM orders WHERE status = 'pending' ORDER BY created_at LIMIT 50;

-- 4. Products of a category in a price range
SELECT p.sku, p.name FROM products p
WHERE p.category_id = 7 AND p.price BETWEEN 100000 AND 500000
ORDER BY p.price;

-- 5. Join: customers of one province with their paid orders
SELECT c.full_name, o.total
FROM customers c
JOIN orders o ON o.customer_id = c.id
WHERE c.province = 'Đà Nẵng' AND o.status = 'paid';

-- 6. Function on column (not sargable)
SELECT id FROM orders WHERE DATE(created_at) = '2026-12-28';

-- 7. Lookup by unique key
SELECT id FROM customers WHERE email = 'an@example.vn';

-- 8. Maintenance job
DELETE FROM orders WHERE status = 'draft' AND created_at < '2026-01-01';
