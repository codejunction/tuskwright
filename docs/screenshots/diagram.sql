-- The schema in docs.png (capture.js): enough tables, in two schemas, to show the ER diagram.
CREATE SCHEMA sales; CREATE SCHEMA hr;
CREATE TABLE sales.customer (id bigint PRIMARY KEY, name text NOT NULL, email character varying(255), referred_by bigint REFERENCES sales.customer(id), created timestamp with time zone DEFAULT now() NOT NULL);
COMMENT ON TABLE sales.customer IS 'People who buy things';
CREATE TABLE sales.address (id bigint PRIMARY KEY, customer_id bigint NOT NULL REFERENCES sales.customer(id), street text, city text, country char(2));
CREATE TABLE sales.category (id integer PRIMARY KEY, parent_id integer REFERENCES sales.category(id), title text NOT NULL);
CREATE TABLE sales.product (id bigint PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL, category_id integer REFERENCES sales.category(id), price numeric(10,2) NOT NULL);
CREATE TABLE sales.orders (id bigint PRIMARY KEY, customer_id bigint NOT NULL REFERENCES sales.customer(id), ship_to bigint REFERENCES sales.address(id), taken_by integer, total numeric(10,2), status text);
CREATE TABLE sales.order_item (order_id bigint REFERENCES sales.orders(id), line integer, product_id bigint NOT NULL REFERENCES sales.product(id), quantity integer NOT NULL, PRIMARY KEY (order_id, line));
CREATE TABLE sales.shipment (id bigint PRIMARY KEY, order_id bigint NOT NULL, line integer NOT NULL, sent timestamp with time zone, FOREIGN KEY (order_id, line) REFERENCES sales.order_item(order_id, line));
CREATE TABLE sales.payment (id bigint PRIMARY KEY, order_id bigint NOT NULL REFERENCES sales.orders(id), amount numeric(10,2) NOT NULL, method text);
CREATE TABLE hr.employee (id integer PRIMARY KEY, name text NOT NULL, manager_id integer REFERENCES hr.employee(id), department_id integer);
CREATE TABLE hr.department (id integer PRIMARY KEY, title text NOT NULL, head_id integer REFERENCES hr.employee(id));
ALTER TABLE hr.employee ADD CONSTRAINT employee_department_fkey FOREIGN KEY (department_id) REFERENCES hr.department(id);
ALTER TABLE sales.orders ADD CONSTRAINT orders_taken_by_fkey FOREIGN KEY (taken_by) REFERENCES hr.employee(id);
CREATE TABLE hr.audit_log (id bigint PRIMARY KEY, at timestamp with time zone, what jsonb);
CREATE TABLE sales.setting (key text PRIMARY KEY, value text);
CREATE VIEW sales.totals AS SELECT customer_id, sum(total) AS total FROM sales.orders GROUP BY customer_id;
