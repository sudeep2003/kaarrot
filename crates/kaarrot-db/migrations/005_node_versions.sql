-- Node.js versions, mirroring php_versions. Rows are derived from installed
-- `node-*` binaries; exactly one is_active row tracks the default node.
CREATE TABLE IF NOT EXISTS node_versions (
    version       TEXT PRIMARY KEY,
    binary_path   TEXT NOT NULL,
    installed_at  TEXT NOT NULL,
    is_active     INTEGER NOT NULL DEFAULT 0
);
