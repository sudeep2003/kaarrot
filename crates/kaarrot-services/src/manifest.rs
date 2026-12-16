#![allow(dead_code)]

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ServiceFamily {
    Database,
    Cache,
    Search,
    Mail,
    Storage,
    Queue,
    AdminUi,
    Web,
    Tool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServiceVersion {
    pub label: String,
    pub binary: String,
    #[serde(default)]
    pub canonical: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_value: Option<String>,
}

impl EnvVar {
    fn unconditional(key: &str, value: &str) -> Self {
        Self { key: key.into(), value: value.into(), when_key: None, when_value: None }
    }

    fn when(key: &str, value: &str, when_key: &str, when_value: &str) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            when_key: Some(when_key.into()),
            when_value: Some(when_value.into()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServiceManifest {
    pub name: String,
    pub display_name: String,
    pub family: ServiceFamily,
    pub default_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
    pub versions: Vec<ServiceVersion>,
    #[serde(default)]
    pub env_vars: Vec<EnvVar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_url: Option<String>,
}

impl ServiceManifest {
    pub fn canonical_version(&self) -> Option<&ServiceVersion> {
        self.versions
            .iter()
            .find(|v| v.canonical)
            .or_else(|| self.versions.first())
    }
}

pub fn mysql_manifest() -> ServiceManifest {
    ServiceManifest {
        name: "mysql".into(),
        display_name: "MySQL".into(),
        family: ServiceFamily::Database,
        default_port: 3306,
        data_dir: Some("mysql-data".into()),
        versions: vec![ServiceVersion {
            label: "8.0 (default)".into(),
            binary: "mysql".into(),
            canonical: true,
        }],
        env_vars: vec![
            EnvVar::when("DB_CONNECTION", "mysql", "DB_CONNECTION", "mysql"),
            EnvVar::when("DB_HOST", "127.0.0.1", "DB_CONNECTION", "mysql"),
            EnvVar::when("DB_PORT", "{{port}}", "DB_CONNECTION", "mysql"),
            EnvVar::when("DB_DATABASE", "{{database}}", "DB_CONNECTION", "mysql"),
            EnvVar::when("DB_USERNAME", "root", "DB_CONNECTION", "mysql"),
            EnvVar::when("DB_PASSWORD", "", "DB_CONNECTION", "mysql"),
        ],
        connection_url: Some("mysql://root@127.0.0.1:{{port}}/{{database}}".into()),
    }
}

pub fn mariadb_manifest() -> ServiceManifest {
    ServiceManifest {
        name: "mariadb".into(),
        display_name: "MariaDB".into(),
        family: ServiceFamily::Database,
        default_port: 3307,
        data_dir: Some("mariadb-data".into()),
        versions: vec![ServiceVersion {
            label: "11.8 LTS (default)".into(),
            binary: "mariadb".into(),
            canonical: true,
        }],
        env_vars: vec![
            EnvVar::when("DB_CONNECTION", "mariadb", "DB_CONNECTION", "mariadb"),
            EnvVar::when("DB_HOST", "127.0.0.1", "DB_CONNECTION", "mariadb"),
            EnvVar::when("DB_PORT", "{{port}}", "DB_CONNECTION", "mariadb"),
            EnvVar::when("DB_DATABASE", "{{database}}", "DB_CONNECTION", "mariadb"),
            EnvVar::when("DB_USERNAME", "root", "DB_CONNECTION", "mariadb"),
            EnvVar::when("DB_PASSWORD", "", "DB_CONNECTION", "mariadb"),
        ],
        connection_url: Some("mysql://root@127.0.0.1:{{port}}/{{database}}".into()),
    }
}

pub fn postgres_manifest() -> ServiceManifest {
    ServiceManifest {
        name: "postgres".into(),
        display_name: "PostgreSQL".into(),
        family: ServiceFamily::Database,
        default_port: 5432,
        data_dir: Some("postgres-data".into()),
        versions: vec![ServiceVersion {
            label: "18 (default)".into(),
            binary: "postgres".into(),
            canonical: true,
        }],
        env_vars: vec![
            EnvVar::when("DB_CONNECTION", "pgsql", "DB_CONNECTION", "pgsql"),
            EnvVar::when("DB_HOST", "127.0.0.1", "DB_CONNECTION", "pgsql"),
            EnvVar::when("DB_PORT", "{{port}}", "DB_CONNECTION", "pgsql"),
            EnvVar::when("DB_DATABASE", "{{database}}", "DB_CONNECTION", "pgsql"),
            EnvVar::when("DB_USERNAME", "postgres", "DB_CONNECTION", "pgsql"),
            EnvVar::when("DB_PASSWORD", "", "DB_CONNECTION", "pgsql"),
        ],
        connection_url: Some("postgresql://postgres@127.0.0.1:{{port}}/{{database}}".into()),
    }
}

#[must_use]
pub fn database_manifest(engine: kaarrot_core::DbEngine) -> ServiceManifest {
    match engine {
        kaarrot_core::DbEngine::Mysql => mysql_manifest(),
        kaarrot_core::DbEngine::Mariadb => mariadb_manifest(),
        kaarrot_core::DbEngine::Postgres => postgres_manifest(),
    }
}

pub fn mailpit_manifest() -> ServiceManifest {
    ServiceManifest {
        name: "mailpit".into(),
        display_name: "Mailpit".into(),
        family: ServiceFamily::Mail,
        default_port: 1025,
        data_dir: None,
        versions: vec![ServiceVersion {
            label: "latest".into(),
            binary: "mailpit".into(),
            canonical: true,
        }],
        env_vars: vec![
            EnvVar::unconditional("MAIL_MAILER", "smtp"),
            EnvVar::unconditional("MAIL_HOST", "{{host}}"),
            EnvVar::unconditional("MAIL_PORT", "{{port}}"),
            EnvVar::unconditional("MAIL_USERNAME", "null"),
            EnvVar::unconditional("MAIL_PASSWORD", "null"),
            EnvVar::unconditional("MAIL_ENCRYPTION", "null"),
        ],
        connection_url: Some("smtp://{{host}}:{{port}}".into()),
    }
}

pub fn redis_manifest() -> ServiceManifest {
    ServiceManifest {
        name: "redis".into(),
        display_name: "Redis".into(),
        family: ServiceFamily::Cache,
        default_port: 6379,
        data_dir: None,
        versions: vec![ServiceVersion {
            label: "latest".into(),
            binary: "redis".into(),
            canonical: true,
        }],
        env_vars: vec![
            EnvVar::unconditional("REDIS_HOST", "{{host}}"),
            EnvVar::unconditional("REDIS_PORT", "{{port}}"),
            EnvVar::unconditional("REDIS_PASSWORD", "null"),
        ],
        connection_url: Some("redis://{{host}}:{{port}}".into()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn mysql_manifest_is_well_formed() {
        let m = mysql_manifest();
        assert_eq!(m.name, "mysql");
        assert_eq!(m.default_port, 3306);
        assert_eq!(m.versions.iter().filter(|v| v.canonical).count(), 1);
        assert_eq!(m.canonical_version().unwrap().binary, "mysql");
    }

    #[test]
    fn db_vars_are_conditional_on_the_mysql_driver() {
        let m = mysql_manifest();
        assert!(!m.env_vars.is_empty());
        for var in &m.env_vars {
            assert_eq!(var.when_key.as_deref(), Some("DB_CONNECTION"));
            assert_eq!(var.when_value.as_deref(), Some("mysql"));
        }
    }

    #[test]
    fn mariadb_and_postgres_manifests_are_well_formed() {
        let maria = mariadb_manifest();
        assert_eq!((maria.name.as_str(), maria.default_port), ("mariadb", 3307));
        assert_eq!(maria.canonical_version().unwrap().binary, "mariadb");
        let pg = postgres_manifest();
        assert_eq!((pg.name.as_str(), pg.default_port), ("postgres", 5432));
        assert_eq!(pg.canonical_version().unwrap().binary, "postgres");
        assert_ne!(maria.default_port, mysql_manifest().default_port);
    }

    #[test]
    fn mariadb_and_postgres_vars_only_follow_their_own_driver() {
        for (m, driver) in [(mariadb_manifest(), "mariadb"), (postgres_manifest(), "pgsql")] {
            assert!(!m.env_vars.is_empty());
            for var in &m.env_vars {
                assert_eq!(var.when_key.as_deref(), Some("DB_CONNECTION"), "{}", var.key);
                assert_eq!(var.when_value.as_deref(), Some(driver), "{}", var.key);
            }
            let gate = m.env_vars.iter().find(|v| v.key == "DB_CONNECTION").unwrap();
            assert_eq!(gate.value, driver, "{}", m.name);
        }
        let user = |m: &ServiceManifest| {
            m.env_vars.iter().find(|v| v.key == "DB_USERNAME").unwrap().value.clone()
        };
        assert_eq!(user(&mariadb_manifest()), "root");
        assert_eq!(user(&postgres_manifest()), "postgres");
    }

    #[test]
    fn database_manifest_matches_each_engine() {
        for engine in kaarrot_core::DbEngine::ALL {
            let m = database_manifest(engine);
            assert_eq!(m.name, engine.as_str());
            assert_eq!(m.default_port, engine.default_port(), "{}", m.name);
        }
    }

    #[test]
    fn mailpit_manifest_uses_smtp_port_and_nulls_auth() {
        let m = mailpit_manifest();
        assert_eq!(m.default_port, 1025);
        assert!(matches!(m.family, ServiceFamily::Mail));
        let pass = m.env_vars.iter().find(|v| v.key == "MAIL_PASSWORD").unwrap();
        assert_eq!(pass.value, "null");
    }

    #[test]
    fn manifest_round_trips_through_json() {
        let m = mysql_manifest();
        let json = serde_json::to_string(&m).unwrap();
        let back: ServiceManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.name, m.name);
        assert_eq!(back.env_vars.len(), m.env_vars.len());
    }
}
