-- Quick Apps Layer 1: track auto-created MySQL database per project
ALTER TABLE projects ADD COLUMN created_database TEXT;

INSERT OR IGNORE INTO settings (key, value, updated_at)
VALUES ('auto_create_database', 'true', datetime('now'));
