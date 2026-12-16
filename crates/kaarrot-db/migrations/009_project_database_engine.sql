-- The server a project's `created_database` lives on: `mysql`, `mariadb` or
-- `postgres` (the `DbEngine` wire spelling). Deleting the project drops the
-- database on this server, not on whichever one happens to be the default.
--
-- Every database created before this column existed was created on MySQL, so
-- those rows are filled in as such. NULL from here on means "no database".
ALTER TABLE projects ADD COLUMN created_database_engine TEXT;
UPDATE projects SET created_database_engine = 'mysql' WHERE created_database IS NOT NULL;
