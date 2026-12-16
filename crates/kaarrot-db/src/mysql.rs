use std::fmt;
use std::time::Duration;

use anyhow::{anyhow, Result};
use sqlx::mysql::{MySqlDatabaseError, MySqlPool, MySqlPoolOptions};
use sqlx::AssertSqlSafe;
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MyServer {
    MySql,
    MariaDb,
}

impl MyServer {
    #[must_use]
    pub const fn default_port(self) -> u16 {
        self.engine().default_port()
    }

    #[must_use]
    pub const fn engine(self) -> kaarrot_core::DbEngine {
        match self {
            Self::MySql => kaarrot_core::DbEngine::Mysql,
            Self::MariaDb => kaarrot_core::DbEngine::Mariadb,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::MySql => "MySQL",
            Self::MariaDb => "MariaDB",
        }
    }

    const fn service_id(self) -> &'static str {
        match self {
            Self::MySql => "mysql",
            Self::MariaDb => "mariadb",
        }
    }

    fn url(port: u16) -> String {
        format!("mysql://root@127.0.0.1:{port}")
    }

    fn not_running(self) -> String {
        format!(
            "{label} isn't running — start it from the Services screen (or `kaarrot start {id}`), then try again.",
            label = self.label(),
            id = self.service_id(),
        )
    }

    fn pool_slot(self) -> &'static PoolSlot {
        match self {
            Self::MySql => &MYSQL_POOL,
            Self::MariaDb => &MARIADB_POOL,
        }
    }
}

const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

type PoolSlot = Mutex<Option<(u16, MySqlPool)>>;
static MYSQL_POOL: PoolSlot = Mutex::const_new(None);
static MARIADB_POOL: PoolSlot = Mutex::const_new(None);

async fn ensure_listening(server: MyServer, port: u16) -> Result<()> {
    let connect = tokio::net::TcpStream::connect(("127.0.0.1", port));
    match tokio::time::timeout(PROBE_TIMEOUT, connect).await {
        Ok(Ok(_)) => Ok(()),
        _ => Err(anyhow!(server.not_running())),
    }
}

async fn pool(server: MyServer, port: u16) -> Result<MySqlPool> {
    ensure_listening(server, port).await?;
    let mut slot = server.pool_slot().lock().await;
    if let Some((cached, pool)) = slot.as_ref() {
        if *cached == port {
            return Ok(pool.clone());
        }
    }
    let pool = MySqlPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&MyServer::url(port))
        .await
        .map_err(|e| connect_error(server, port, e))?;
    let stale = slot.replace((port, pool.clone()));
    drop(slot);
    if let Some((_, stale)) = stale {
        stale.close().await;
    }
    Ok(pool)
}

fn connect_error(server: MyServer, port: u16, e: sqlx::Error) -> anyhow::Error {
    let msg = e.to_string().to_lowercase();
    let refused = matches!(e, sqlx::Error::Io(_))
        || msg.contains("connection refused")
        || msg.contains("actively refused")
        || msg.contains("10061")
        || msg.contains("os error 111");
    if refused {
        anyhow!(server.not_running())
    } else {
        anyhow!("Could not connect to {} at {}: {e}", server.label(), MyServer::url(port))
    }
}

pub async fn list_databases() -> Result<Vec<String>> {
    list_databases_on(MyServer::MySql, MyServer::MySql.default_port()).await
}

pub async fn list_databases_on(server: MyServer, port: u16) -> Result<Vec<String>> {
    let pool = pool(server, port).await?;
    let rows: Vec<(String,)> = sqlx::query_as("SHOW DATABASES")
        .fetch_all(&pool)
        .await
        .map_err(|e| anyhow!("SHOW DATABASES failed: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|(name,)| name)
        .filter(|n| !is_system_db(n))
        .filter(|n| validate_existing_db_name(n).is_ok())
        .collect())
}

pub async fn create_database(name: &str) -> Result<()> {
    create_database_on(MyServer::MySql, MyServer::MySql.default_port(), name).await
}

pub async fn create_database_on(server: MyServer, port: u16, name: &str) -> Result<()> {
    validate_db_name(name)?;
    let pool = pool(server, port).await?;
    sqlx::query(AssertSqlSafe(create_sql(name)))
        .execute(&pool)
        .await
        .map_err(|e| anyhow::Error::new(e).context("CREATE DATABASE failed"))?;
    Ok(())
}

pub async fn drop_database(name: &str) -> Result<()> {
    drop_database_on(MyServer::MySql, MyServer::MySql.default_port(), name).await
}

pub async fn drop_database_on(server: MyServer, port: u16, name: &str) -> Result<()> {
    validate_existing_db_name(name)?;
    if is_system_db(name) {
        return Err(anyhow!("Cannot drop system database `{name}`"));
    }
    let pool = pool(server, port).await?;
    sqlx::query(AssertSqlSafe(drop_sql(name)))
        .execute(&pool)
        .await
        .map_err(|e| anyhow::Error::new(e).context("DROP DATABASE failed"))?;
    Ok(())
}

fn create_sql(name: &str) -> String {
    format!(
        "CREATE DATABASE `{}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci",
        escape_ident(name)
    )
}

fn drop_sql(name: &str) -> String {
    format!("DROP DATABASE `{}`", escape_ident(name))
}

#[must_use]
pub fn is_system_db(name: &str) -> bool {
    const SYSTEM: [&str; 4] = ["information_schema", "mysql", "performance_schema", "sys"];
    let lower = name.to_ascii_lowercase();
    SYSTEM.contains(&lower.as_str())
}

pub const MAX_DB_NAME_LEN: usize = 63;

const DERIVED_DB_PREFIX: &str = "db_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbNameError {
    Empty,
    TooLong,
    BadStart,
    BadChar(char),
}

impl fmt::Display for DbNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Database name cannot be empty"),
            Self::TooLong => write!(
                f,
                "Database name must be {MAX_DB_NAME_LEN} characters or fewer"
            ),
            Self::BadStart => {
                f.write_str("Database name must start with a letter or underscore")
            }
            Self::BadChar(c) => write!(
                f,
                "Database name contains an invalid character {c:?} — use only letters, numbers, and underscores"
            ),
        }
    }
}

impl std::error::Error for DbNameError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExistingDbNameError {
    Empty,
    Nul,
}

impl fmt::Display for ExistingDbNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Database name cannot be empty"),
            Self::Nul => f.write_str("Database name must not contain a NUL character"),
        }
    }
}

impl std::error::Error for ExistingDbNameError {}

pub fn validate_db_name(name: &str) -> Result<(), DbNameError> {
    if name.is_empty() {
        return Err(DbNameError::Empty);
    }
    if name.len() > MAX_DB_NAME_LEN {
        return Err(DbNameError::TooLong);
    }
    let mut chars = name.chars();
    if let Some(first) = chars.next() {
        if !(first.is_ascii_alphabetic() || first == '_') {
            return Err(DbNameError::BadStart);
        }
    }
    for c in chars {
        if !(c.is_ascii_alphanumeric() || c == '_') {
            return Err(DbNameError::BadChar(c));
        }
    }
    Ok(())
}

pub fn validate_existing_db_name(name: &str) -> Result<(), ExistingDbNameError> {
    if name.is_empty() {
        return Err(ExistingDbNameError::Empty);
    }
    if name.contains('\0') {
        return Err(ExistingDbNameError::Nul);
    }
    Ok(())
}

#[must_use]
pub fn derive_db_name(slug: &str) -> String {
    let mut name: String = slug
        .chars()
        .map(|c| if c == '-' { '_' } else { c })
        .collect();
    let starts_ok = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !starts_ok {
        name.insert_str(0, DERIVED_DB_PREFIX);
    }
    truncate_on_boundary(&mut name, MAX_DB_NAME_LEN);
    name
}

pub const DB_NAME_PREFIX_LEN: usize = 8;

#[must_use]
pub fn random_db_prefix() -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const LETTERS_AND_DIGITS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let pick = |set: &[u8]| {
        set.get(rand::random_range(..set.len()))
            .map_or('a', |b| char::from(*b))
    };
    std::iter::once(pick(LETTERS))
        .chain((1..DB_NAME_PREFIX_LEN).map(|_| pick(LETTERS_AND_DIGITS)))
        .collect()
}

#[must_use]
pub fn project_db_name(prefix: &str, slug: &str) -> String {
    let mut site: String = slug
        .chars()
        .map(|c| if c == '-' { '_' } else { c })
        .collect();
    truncate_on_boundary(&mut site, MAX_DB_NAME_LEN.saturating_sub(prefix.len() + 1));
    format!("{prefix}_{site}")
}

fn truncate_on_boundary(name: &mut String, max: usize) {
    if name.len() > max {
        let end = (0..=max).rev().find(|i| name.is_char_boundary(*i)).unwrap_or(0);
        name.truncate(end);
    }
}

fn escape_ident(name: &str) -> String {
    name.replace('`', "``")
}

pub fn is_database_exists_error(err: &anyhow::Error) -> bool {
    let typed = err.chain().any(|cause| {
        cause
            .downcast_ref::<sqlx::Error>()
            .and_then(|e| match e {
                sqlx::Error::Database(db) => db.try_downcast_ref::<MySqlDatabaseError>(),
                _ => None,
            })
            .is_some_and(|my| my.number() == 1007)
    });
    typed || err.to_string().contains("1007")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {

    #[tokio::test]
    async fn a_closed_port_is_reported_as_not_running_immediately() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let started = std::time::Instant::now();
        let err = super::ensure_listening(super::MyServer::MySql, port).await.unwrap_err();
        assert!(err.to_string().contains("MySQL isn't running"), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_millis(1500), "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_listening_port_passes_the_probe() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(super::ensure_listening(super::MyServer::MySql, port).await.is_ok());
    }
    use super::*;

    #[test]
    fn validate_db_name_accepts_reasonable_names() {
        for ok in ["app", "my_app", "normal_name", "App2", "_hidden", "a", "A1_b2"] {
            assert!(validate_db_name(ok).is_ok(), "{ok} should be valid");
        }
    }

    #[test]
    fn validate_db_name_rejects_injection_and_bad_input() {
        assert_eq!(validate_db_name(""), Err(DbNameError::Empty));
        for bad in ["my; drop --", "a b", "a`b", "a\"b", "a'b", "a-b", "a.b", "a\nb", "naïve"] {
            assert!(
                matches!(validate_db_name(bad), Err(DbNameError::BadChar(_))),
                "{bad:?} should be rejected as a bad character"
            );
        }
    }

    #[test]
    fn validate_db_name_rejects_a_digit_or_symbol_first_character() {
        assert_eq!(validate_db_name("3d_shop"), Err(DbNameError::BadStart));
        assert_eq!(validate_db_name("1db"), Err(DbNameError::BadStart));
        assert_eq!(validate_db_name("-db"), Err(DbNameError::BadStart));
    }

    #[test]
    fn validate_db_name_caps_length_at_the_engine_limit() {
        assert!(validate_db_name(&"a".repeat(MAX_DB_NAME_LEN)).is_ok());
        assert_eq!(
            validate_db_name(&"a".repeat(MAX_DB_NAME_LEN + 1)),
            Err(DbNameError::TooLong)
        );
    }

    #[test]
    fn validate_existing_db_name_accepts_names_the_engine_allows() {
        let over_cap = "a".repeat(MAX_DB_NAME_LEN + 1);
        for ok in [
            "legacy-app",
            "-leading",
            "has spaces",
            "naïve 日本語",
            "quote\"",
            "back`tick",
            "a.b",
            over_cap.as_str(),
        ] {
            assert!(
                validate_existing_db_name(ok).is_ok(),
                "{ok:?} should be droppable"
            );
            assert!(validate_db_name(ok).is_err(), "{ok:?} should not be creatable");
        }
    }

    #[test]
    fn validate_existing_db_name_only_rejects_empty_and_nul() {
        assert_eq!(validate_existing_db_name(""), Err(ExistingDbNameError::Empty));
        assert_eq!(
            validate_existing_db_name("bad\0name"),
            Err(ExistingDbNameError::Nul)
        );
    }

    #[test]
    fn is_system_db_blacklist() {
        assert!(is_system_db("mysql"));
        assert!(is_system_db("information_schema"));
        assert!(is_system_db("performance_schema"));
        assert!(is_system_db("sys"));
        assert!(!is_system_db("my_app"));
    }

    #[test]
    fn is_system_db_is_case_insensitive() {
        for name in ["MySQL", "MYSQL", "INFORMATION_SCHEMA", "Performance_Schema", "SYS"] {
            assert!(is_system_db(name), "{name} should be treated as a system db");
        }
    }

    #[tokio::test]
    async fn each_server_of_the_family_has_its_own_port_and_name() {
        assert_eq!(MyServer::MySql.default_port(), 3306);
        assert_eq!(MyServer::MariaDb.default_port(), 3307);
        assert_eq!(MyServer::url(3307), "mysql://root@127.0.0.1:3307");
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let err = ensure_listening(MyServer::MariaDb, port).await.unwrap_err().to_string();
        assert!(err.starts_with("MariaDB isn't running"), "{err}");
        assert!(err.contains("kaarrot start mariadb"), "{err}");
    }

    #[tokio::test]
    async fn operations_use_the_port_they_are_given() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let message = b"Host is not allowed";
            let mut payload = vec![0xff, 0x6a, 0x04];
            payload.extend_from_slice(message);
            let mut packet = vec![u8::try_from(payload.len()).unwrap(), 0, 0, 0];
            packet.extend_from_slice(&payload);
            while let Ok((mut socket, _)) = listener.accept().await {
                let _ = socket.write_all(&packet).await;
            }
        });
        let server = MyServer::MariaDb;
        let at = format!("mysql://root@127.0.0.1:{port}");
        for err in [
            list_databases_on(server, port).await.unwrap_err(),
            create_database_on(server, port, "shop").await.unwrap_err(),
            drop_database_on(server, port, "shop").await.unwrap_err(),
        ] {
            assert!(err.to_string().contains(&at), "{err}");
        }
    }

    #[test]
    fn the_family_shares_one_quoted_dialect() {
        assert_eq!(
            create_sql("a`b"),
            "CREATE DATABASE `a``b` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
        );
        assert_eq!(drop_sql("legacy-app"), "DROP DATABASE `legacy-app`");
    }

    #[test]
    fn escape_ident_doubles_backticks() {
        assert_eq!(escape_ident("a`b"), "a``b");
        assert_eq!(escape_ident("plain"), "plain");
    }

    #[test]
    fn derive_db_name_maps_hyphens_to_underscores() {
        assert_eq!(derive_db_name("my-blog"), "my_blog");
        assert_eq!(derive_db_name("blog"), "blog");
    }

    #[test]
    fn derive_db_name_prefixes_digit_leading_slugs() {
        assert_eq!(derive_db_name("3d-shop"), "db_3d_shop");
        assert!(validate_db_name(&derive_db_name("3d-shop")).is_ok());
        assert!(validate_db_name(&derive_db_name("42")).is_ok());
    }

    #[test]
    fn derive_db_name_truncates_after_the_prefix_so_the_cap_still_holds() {
        let derived = derive_db_name(&"9".repeat(MAX_DB_NAME_LEN));
        assert_eq!(derived.len(), MAX_DB_NAME_LEN);
        assert!(derived.starts_with("db_"));
        assert!(validate_db_name(&derived).is_ok());

        let long = derive_db_name(&"a".repeat(MAX_DB_NAME_LEN * 2));
        assert_eq!(long.len(), MAX_DB_NAME_LEN);
        assert!(validate_db_name(&long).is_ok());
    }

    #[test]
    fn derive_db_name_output_always_passes_the_strict_validator() {
        for slug in [
            "blog", "my-blog", "3d-shop", "42", "-leading", "a", "9", "x-y-z-9",
            "a-very-long-project-name-that-keeps-going-and-going-and-going-past-the-cap",
        ] {
            let derived = derive_db_name(slug);
            assert!(
                validate_db_name(&derived).is_ok(),
                "{slug:?} derived {derived:?}, which the validator rejects"
            );
        }
    }

    #[test]
    fn a_random_prefix_is_lowercase_letters_and_digits_led_by_a_letter() {
        let prefixes: Vec<String> = (0..200).map(|_| random_db_prefix()).collect();
        for p in &prefixes {
            assert_eq!(p.len(), DB_NAME_PREFIX_LEN, "{p}");
            assert!(p.starts_with(|c: char| c.is_ascii_lowercase()), "{p}");
            assert!(
                p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
                "{p}"
            );
        }
        let distinct: std::collections::HashSet<&String> = prefixes.iter().collect();
        assert!(distinct.len() > 190, "prefixes repeat: {} distinct of 200", distinct.len());
    }

    #[test]
    fn a_project_database_is_the_prefix_then_the_site() {
        assert_eq!(project_db_name("ddsa75fw", "shop"), "ddsa75fw_shop");
        assert_eq!(project_db_name("ddsa75fw", "my-blog"), "ddsa75fw_my_blog");
        assert_eq!(project_db_name("ddsa75fw", "3d-shop"), "ddsa75fw_3d_shop");
    }

    #[test]
    fn a_project_database_name_always_passes_the_strict_validator() {
        for slug in [
            "blog", "my-blog", "3d-shop", "42", "-leading", "a", "9", "x-y-z-9",
            "a-very-long-project-name-that-keeps-going-and-going-and-going-past-the-cap",
        ] {
            let name = project_db_name(&random_db_prefix(), slug);
            assert!(name.len() <= MAX_DB_NAME_LEN, "{name}");
            assert!(
                validate_db_name(&name).is_ok(),
                "{slug:?} made {name:?}, which the validator rejects"
            );
        }
        let long = project_db_name("ddsa75fw", &"a".repeat(MAX_DB_NAME_LEN * 2));
        assert_eq!(long.len(), MAX_DB_NAME_LEN);
        assert!(long.starts_with("ddsa75fw_a"));
    }
}
