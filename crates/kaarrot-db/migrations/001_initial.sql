CREATE TABLE IF NOT EXISTS projects (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL UNIQUE,
    domain       TEXT NOT NULL,
    php_version  TEXT NOT NULL,
    root_path    TEXT NOT NULL,
    ssl_enabled  INTEGER NOT NULL DEFAULT 1,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS php_versions (
    version       TEXT PRIMARY KEY,
    binary_path   TEXT NOT NULL,
    installed_at  TEXT NOT NULL,
    is_active     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS settings (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS binaries (
    name          TEXT PRIMARY KEY,
    version       TEXT NOT NULL,
    install_path  TEXT NOT NULL,
    installed_at  TEXT NOT NULL
);
