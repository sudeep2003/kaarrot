use std::ffi::OsString;
use std::process::Command as StdCommand;
use std::sync::Arc;

use kaarrot_core::domain::service_directives::{self, OverrideDialect};
use crate::supervise::supervisor::{StopProtocol, SupervisorPolicy};

use crate::base::config_render;
use crate::base::error::ServiceError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceKind {
    Cache,
    Database,
    Search,
    AppServer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatadirScope {
    Shared,
    Major,
    Version,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Multiplicity {
    Single,
    PerSite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadinessKind {
    RedisPing,
    MySqlHandshake,
    PostgresStartup,
    MeilisearchHealth,
    TcpConnect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlEngine {
    MySql,
    MariaDb,
    Postgres,
}

impl SqlEngine {
    #[must_use]
    pub const fn client_binary(self) -> &'static str {
        match self {
            SqlEngine::MySql => "mysql",
            SqlEngine::MariaDb => "mariadb",
            SqlEngine::Postgres => "psql",
        }
    }

    #[must_use]
    pub const fn dump_binary(self) -> &'static str {
        match self {
            SqlEngine::MySql => "mysqldump",
            SqlEngine::MariaDb => "mariadb-dump",
            SqlEngine::Postgres => "pg_dump",
        }
    }
}

pub struct LaunchContext<'a> {
    pub port: u16,
    pub program: &'a std::path::Path,
    pub config_path: &'a std::path::Path,
    pub datadir: &'a std::path::Path,
    pub log_path: &'a std::path::Path,
    pub geo_env: &'a [(OsString, OsString)],
    pub cwd: Option<&'a std::path::Path>,
}

pub struct LaunchPlan {
    pub command: StdCommand,
    pub capture_output_to_log: bool,
}

pub trait ServiceDefinition: Send + Sync + 'static {
    fn id(&self) -> &'static str;

    fn display_name(&self) -> &'static str;

    fn kind(&self) -> ServiceKind;

    fn multiplicity(&self) -> Multiplicity;

    fn default_autostart(&self) -> bool;

    fn default_port(&self) -> u16;

    fn requires_version(&self) -> bool;

    fn requires_site(&self) -> bool {
        matches!(self.multiplicity(), Multiplicity::PerSite)
    }

    fn server_binary(&self) -> Option<&'static str>;

    fn datadir_scope(&self) -> DatadirScope {
        DatadirScope::Shared
    }

    fn init_binary(&self) -> Option<&'static str> {
        None
    }

    fn needs_init(&self) -> bool {
        self.init_binary().is_some()
    }

    fn supervisor_policy(&self) -> SupervisorPolicy;

    fn readiness(&self) -> ReadinessKind;

    fn stop_protocol(&self) -> StopProtocol {
        StopProtocol::GroupTerm
    }

    fn proxy_path(&self) -> Option<&'static str> {
        None
    }

    fn as_database(&self) -> Option<SqlEngine> {
        None
    }

    fn injects_geo_data(&self) -> bool {
        false
    }

    fn preloads_bundled_extensions(&self) -> bool {
        false
    }

    fn init_args(&self, staging: &std::path::Path) -> Vec<OsString> {
        let _ = staging;
        Vec::new()
    }

    fn is_initialized(&self, datadir: &std::path::Path) -> bool {
        let _ = datadir;
        true
    }

    fn bootstrap_sql(&self) -> Option<&'static str> {
        None
    }

    fn render_config(
        &self,
        port: u16,
        datadir: &std::path::Path,
        socket: &std::path::Path,
        log_path: &std::path::Path,
        init_file: &std::path::Path,
        preload_libraries: &[&str],
    ) -> Option<String> {
        let _ = (
            port,
            datadir,
            socket,
            log_path,
            init_file,
            preload_libraries,
        );
        None
    }

    fn override_capability(&self) -> Option<OverrideDialect> {
        service_directives::dialect_for(self.id())
    }

    fn uses_unix_socket(&self) -> bool {
        false
    }

    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError>;
}

#[derive(Clone)]
pub struct ServiceRegistry {
    types: Vec<Arc<dyn ServiceDefinition>>,
}

impl ServiceRegistry {
    #[must_use]
    pub fn builtin() -> Self {
        Self {
            types: vec![
                Arc::new(Redis),
                Arc::new(MySql),
                Arc::new(MariaDb),
                Arc::new(Postgres),
                Arc::new(Meilisearch),
                Arc::new(Reverb),
            ],
        }
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<Arc<dyn ServiceDefinition>> {
        self.types.iter().find(|t| t.id() == id).map(Arc::clone)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn ServiceDefinition>> {
        self.types.iter()
    }

    pub fn single_instance(&self) -> impl Iterator<Item = &Arc<dyn ServiceDefinition>> {
        self.types
            .iter()
            .filter(|t| matches!(t.multiplicity(), Multiplicity::Single))
    }
}

impl Default for ServiceRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

pub struct Redis;
pub struct MySql;
pub struct MariaDb;
pub struct Postgres;
pub struct Meilisearch;

impl ServiceDefinition for Redis {
    fn id(&self) -> &'static str {
        "redis"
    }
    fn display_name(&self) -> &'static str {
        "Redis (Valkey)"
    }
    fn kind(&self) -> ServiceKind {
        ServiceKind::Cache
    }
    fn multiplicity(&self) -> Multiplicity {
        Multiplicity::Single
    }
    fn default_autostart(&self) -> bool {
        true
    }
    fn default_port(&self) -> u16 {
        6379
    }
    fn requires_version(&self) -> bool {
        true
    }
    fn server_binary(&self) -> Option<&'static str> {
        Some("valkey-server")
    }
    fn supervisor_policy(&self) -> SupervisorPolicy {
        SupervisorPolicy::database()
    }
    fn readiness(&self) -> ReadinessKind {
        ReadinessKind::RedisPing
    }
    fn render_config(
        &self,
        port: u16,
        datadir: &std::path::Path,
        _socket: &std::path::Path,
        log_path: &std::path::Path,
        _init_file: &std::path::Path,
        _preload_libraries: &[&str],
    ) -> Option<String> {
        Some(config_render::render_redis_conf(port, datadir, log_path))
    }
    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError> {
        let mut command = base_command(ctx);
        command.arg(ctx.config_path);
        Ok(LaunchPlan {
            command,
            capture_output_to_log: true,
        })
    }
}

impl ServiceDefinition for MySql {
    fn id(&self) -> &'static str {
        "mysql"
    }
    fn display_name(&self) -> &'static str {
        "MySQL"
    }
    fn kind(&self) -> ServiceKind {
        ServiceKind::Database
    }
    fn multiplicity(&self) -> Multiplicity {
        Multiplicity::Single
    }
    fn default_autostart(&self) -> bool {
        true
    }
    fn default_port(&self) -> u16 {
        3306
    }
    fn requires_version(&self) -> bool {
        true
    }
    fn server_binary(&self) -> Option<&'static str> {
        Some("mysqld")
    }
    fn init_binary(&self) -> Option<&'static str> {
        Some("mysqld")
    }
    fn supervisor_policy(&self) -> SupervisorPolicy {
        SupervisorPolicy::database()
    }
    fn readiness(&self) -> ReadinessKind {
        ReadinessKind::MySqlHandshake
    }
    fn as_database(&self) -> Option<SqlEngine> {
        Some(SqlEngine::MySql)
    }
    fn init_args(&self, staging: &std::path::Path) -> Vec<OsString> {
        vec![
            OsString::from("--no-defaults"),
            OsString::from("--initialize-insecure"),
            OsString::from(format!("--datadir={}", staging.display())),
        ]
    }
    fn is_initialized(&self, datadir: &std::path::Path) -> bool {
        datadir.join("mysql").is_dir()
    }
    fn bootstrap_sql(&self) -> Option<&'static str> {
        Some(config_render::render_my_bootstrap_sql())
    }
    fn uses_unix_socket(&self) -> bool {
        true
    }
    fn render_config(
        &self,
        port: u16,
        datadir: &std::path::Path,
        socket: &std::path::Path,
        log_path: &std::path::Path,
        init_file: &std::path::Path,
        _preload_libraries: &[&str],
    ) -> Option<String> {
        Some(config_render::render_my_cnf(
            port, datadir, socket, log_path, init_file,
        ))
    }
    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError> {
        Ok(my_family_plan(ctx))
    }
}

impl ServiceDefinition for MariaDb {
    fn id(&self) -> &'static str {
        "mariadb"
    }
    fn display_name(&self) -> &'static str {
        "MariaDB"
    }
    fn kind(&self) -> ServiceKind {
        ServiceKind::Database
    }
    fn multiplicity(&self) -> Multiplicity {
        Multiplicity::Single
    }
    fn default_autostart(&self) -> bool {
        true
    }
    fn default_port(&self) -> u16 {
        3306
    }
    fn requires_version(&self) -> bool {
        true
    }
    fn server_binary(&self) -> Option<&'static str> {
        Some("mariadbd")
    }
    fn init_binary(&self) -> Option<&'static str> {
        Some("mariadb-install-db")
    }
    fn supervisor_policy(&self) -> SupervisorPolicy {
        SupervisorPolicy::database()
    }
    fn readiness(&self) -> ReadinessKind {
        ReadinessKind::MySqlHandshake
    }
    fn as_database(&self) -> Option<SqlEngine> {
        Some(SqlEngine::MariaDb)
    }
    fn init_args(&self, staging: &std::path::Path) -> Vec<OsString> {
        vec![
            OsString::from("--no-defaults"),
            OsString::from("--basedir=."),
            OsString::from(format!("--datadir={}", staging.display())),
            OsString::from("--auth-root-authentication-method=normal"),
        ]
    }
    fn is_initialized(&self, datadir: &std::path::Path) -> bool {
        datadir.join("mysql").is_dir()
    }
    fn bootstrap_sql(&self) -> Option<&'static str> {
        Some(config_render::render_my_bootstrap_sql())
    }
    fn uses_unix_socket(&self) -> bool {
        true
    }
    fn render_config(
        &self,
        port: u16,
        datadir: &std::path::Path,
        socket: &std::path::Path,
        log_path: &std::path::Path,
        init_file: &std::path::Path,
        _preload_libraries: &[&str],
    ) -> Option<String> {
        Some(config_render::render_my_cnf(
            port, datadir, socket, log_path, init_file,
        ))
    }
    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError> {
        Ok(my_family_plan(ctx))
    }
}

impl ServiceDefinition for Postgres {
    fn id(&self) -> &'static str {
        "postgres"
    }
    fn display_name(&self) -> &'static str {
        "PostgreSQL"
    }
    fn kind(&self) -> ServiceKind {
        ServiceKind::Database
    }
    fn multiplicity(&self) -> Multiplicity {
        Multiplicity::Single
    }
    fn default_autostart(&self) -> bool {
        true
    }
    fn default_port(&self) -> u16 {
        5432
    }
    fn requires_version(&self) -> bool {
        true
    }
    fn server_binary(&self) -> Option<&'static str> {
        Some("postgres")
    }
    fn datadir_scope(&self) -> DatadirScope {
        DatadirScope::Major
    }
    fn init_binary(&self) -> Option<&'static str> {
        Some("initdb")
    }
    fn supervisor_policy(&self) -> SupervisorPolicy {
        SupervisorPolicy::database()
    }
    fn readiness(&self) -> ReadinessKind {
        ReadinessKind::PostgresStartup
    }
    fn stop_protocol(&self) -> StopProtocol {
        StopProtocol::MasterInterrupt
    }
    fn as_database(&self) -> Option<SqlEngine> {
        Some(SqlEngine::Postgres)
    }
    fn injects_geo_data(&self) -> bool {
        true
    }
    fn preloads_bundled_extensions(&self) -> bool {
        true
    }
    fn init_args(&self, staging: &std::path::Path) -> Vec<OsString> {
        vec![
            OsString::from("-D"),
            staging.as_os_str().to_os_string(),
            OsString::from("--auth=trust"),
            OsString::from("-U"),
            OsString::from("postgres"),
            OsString::from("-E"),
            OsString::from("UTF8"),
        ]
    }
    fn is_initialized(&self, datadir: &std::path::Path) -> bool {
        datadir.join("PG_VERSION").is_file()
    }
    fn render_config(
        &self,
        port: u16,
        datadir: &std::path::Path,
        _socket: &std::path::Path,
        _log_path: &std::path::Path,
        _init_file: &std::path::Path,
        preload_libraries: &[&str],
    ) -> Option<String> {
        Some(config_render::render_postgresql_conf(
            port,
            datadir,
            preload_libraries,
        ))
    }
    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError> {
        let mut command = base_command(ctx);
        command
            .arg("-D")
            .arg(ctx.datadir)
            .arg("-c")
            .arg(format!("config_file={}", ctx.config_path.display()));
        Ok(LaunchPlan {
            command,
            capture_output_to_log: true,
        })
    }
}

impl ServiceDefinition for Meilisearch {
    fn id(&self) -> &'static str {
        "meilisearch"
    }
    fn display_name(&self) -> &'static str {
        "Meilisearch"
    }
    fn kind(&self) -> ServiceKind {
        ServiceKind::Search
    }
    fn multiplicity(&self) -> Multiplicity {
        Multiplicity::Single
    }
    fn default_autostart(&self) -> bool {
        true
    }
    fn default_port(&self) -> u16 {
        7700
    }
    fn requires_version(&self) -> bool {
        true
    }
    fn server_binary(&self) -> Option<&'static str> {
        Some("meilisearch")
    }
    fn datadir_scope(&self) -> DatadirScope {
        DatadirScope::Version
    }
    fn supervisor_policy(&self) -> SupervisorPolicy {
        SupervisorPolicy::database()
    }
    fn readiness(&self) -> ReadinessKind {
        ReadinessKind::MeilisearchHealth
    }
    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError> {
        let mut command = base_command(ctx);
        command
            .arg("--http-addr")
            .arg(format!("127.0.0.1:{}", ctx.port))
            .arg("--db-path")
            .arg(ctx.datadir)
            .arg("--dump-dir")
            .arg(ctx.datadir.join("dumps"))
            .arg("--snapshot-dir")
            .arg(ctx.datadir.join("snapshots"))
            .arg("--env")
            .arg("development")
            .arg("--no-analytics");
        Ok(LaunchPlan {
            command,
            capture_output_to_log: true,
        })
    }
}

pub struct Reverb;

impl ServiceDefinition for Reverb {
    fn id(&self) -> &'static str {
        "reverb"
    }
    fn display_name(&self) -> &'static str {
        "Reverb"
    }
    fn kind(&self) -> ServiceKind {
        ServiceKind::AppServer
    }
    fn multiplicity(&self) -> Multiplicity {
        Multiplicity::PerSite
    }
    fn default_autostart(&self) -> bool {
        false
    }
    fn default_port(&self) -> u16 {
        8080
    }
    fn requires_version(&self) -> bool {
        false
    }
    fn server_binary(&self) -> Option<&'static str> {
        None
    }
    fn supervisor_policy(&self) -> SupervisorPolicy {
        SupervisorPolicy::reverb()
    }
    fn readiness(&self) -> ReadinessKind {
        ReadinessKind::TcpConnect
    }
    fn proxy_path(&self) -> Option<&'static str> {
        Some("/app")
    }
    fn plan_launch(&self, ctx: &LaunchContext<'_>) -> Result<LaunchPlan, ServiceError> {
        let mut command = StdCommand::new(ctx.program);
        command
            .arg("artisan")
            .arg("reverb:start")
            .arg("--host=127.0.0.1")
            .arg(format!("--port={}", ctx.port));
        if let Some(cwd) = ctx.cwd {
            command.current_dir(cwd);
        }
        Ok(LaunchPlan {
            command,
            capture_output_to_log: true,
        })
    }
}

fn base_command(ctx: &LaunchContext<'_>) -> StdCommand {
    let mut cmd = StdCommand::new(ctx.program);
    for (key, value) in ctx.geo_env {
        cmd.env(key, value);
    }
    cmd
}

fn my_family_plan(ctx: &LaunchContext<'_>) -> LaunchPlan {
    let mut command = base_command(ctx);
    command.arg(format!("--defaults-file={}", ctx.config_path.display()));
    LaunchPlan {
        command,
        capture_output_to_log: true,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn reg() -> ServiceRegistry {
        ServiceRegistry::builtin()
    }

    fn datadir_child(base: &str, leaf: &str) -> String {
        std::path::Path::new(base)
            .join(leaf)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn registry_lookup_round_trips_every_type() {
        let r = reg();
        for id in ["redis", "mysql", "mariadb", "postgres", "meilisearch"] {
            assert_eq!(r.get(id).map(|d| d.id()), Some(id));
        }
        assert!(r.get("nope").is_none());
    }

    #[test]
    fn registry_has_five_single_and_one_per_site() {
        let r = reg();
        assert_eq!(r.iter().count(), 6);
        assert_eq!(r.single_instance().count(), 5);
        for id in ["redis", "mysql", "mariadb", "postgres", "meilisearch"] {
            assert!(matches!(
                r.get(id).unwrap().multiplicity(),
                Multiplicity::Single
            ));
        }
    }

    #[test]
    fn reverb_is_a_per_site_versionless_app_server() {
        let d = reg().get("reverb").unwrap();
        assert!(matches!(d.multiplicity(), Multiplicity::PerSite));
        assert!(d.requires_site());
        assert!(!d.requires_version());
        assert!(!d.default_autostart());
        assert_eq!(d.kind(), ServiceKind::AppServer);
        assert_eq!(d.default_port(), 8080);
        assert!(d.server_binary().is_none());
        assert!(d.as_database().is_none());
        assert!(!d.needs_init());
        assert_eq!(d.readiness(), ReadinessKind::TcpConnect);
    }

    #[test]
    fn reverb_plan_launch_runs_artisan_reverb_start_in_cwd() {
        let php = std::path::Path::new("/php/bin/php");
        let docroot = std::path::Path::new("/sites/blog");
        let ctx = LaunchContext {
            port: 8081,
            program: php,
            config_path: std::path::Path::new(""),
            datadir: std::path::Path::new(""),
            log_path: std::path::Path::new("/l/reverb.log"),
            geo_env: &[],
            cwd: Some(docroot),
        };
        let plan = Reverb.plan_launch(&ctx).unwrap();
        assert_eq!(plan.command.get_program(), php.as_os_str());
        let args: Vec<String> = plan
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec!["artisan", "reverb:start", "--host=127.0.0.1", "--port=8081"]
        );
        assert_eq!(plan.command.get_current_dir(), Some(docroot));
        assert!(plan.capture_output_to_log);
    }

    #[test]
    fn default_ports_are_unprivileged() {
        for d in reg().iter() {
            assert!(d.default_port() > 1024, "{} port privileged", d.id());
        }
    }

    #[test]
    fn redis_is_cache_and_needs_no_init() {
        let d = reg().get("redis").unwrap();
        assert_eq!(d.kind(), ServiceKind::Cache);
        assert!(!d.needs_init());
        assert_eq!(d.server_binary(), Some("valkey-server"));
        assert!(d.as_database().is_none());
    }

    #[test]
    fn meilisearch_metadata_and_launch_are_safe_for_local_development() {
        let d = reg().get("meilisearch").unwrap();
        assert_eq!(d.kind(), ServiceKind::Search);
        assert_eq!(d.default_port(), 7700);
        assert!(d.default_autostart());
        assert_eq!(d.readiness(), ReadinessKind::MeilisearchHealth);
        let ctx = LaunchContext {
            port: 7701,
            program: std::path::Path::new("/bin/meilisearch"),
            config_path: std::path::Path::new(""),
            datadir: std::path::Path::new("/data/meili"),
            log_path: std::path::Path::new("/logs/meili.log"),
            geo_env: &[],
            cwd: None,
        };
        let plan = d.plan_launch(&ctx).unwrap();
        let args: Vec<String> = plan
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let expected: Vec<String> = vec![
            "--http-addr".to_owned(),
            "127.0.0.1:7701".to_owned(),
            "--db-path".to_owned(),
            "/data/meili".to_owned(),
            "--dump-dir".to_owned(),
            datadir_child("/data/meili", "dumps"),
            "--snapshot-dir".to_owned(),
            datadir_child("/data/meili", "snapshots"),
            "--env".to_owned(),
            "development".to_owned(),
            "--no-analytics".to_owned(),
        ];
        assert_eq!(args, expected);
        assert!(plan.capture_output_to_log);
    }

    #[test]
    fn meilisearch_pins_dump_and_snapshot_dirs_under_the_datadir() {
        let ctx = LaunchContext {
            port: 7700,
            program: std::path::Path::new("/bin/meilisearch"),
            config_path: std::path::Path::new(""),
            datadir: std::path::Path::new("/data/meili"),
            log_path: std::path::Path::new("/logs/meili.log"),
            geo_env: &[],
            cwd: None,
        };
        let plan = reg().get("meilisearch").unwrap().plan_launch(&ctx).unwrap();
        let args: Vec<_> = plan
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

        for (flag, expected) in [
            ("--dump-dir", datadir_child("/data/meili", "dumps")),
            ("--snapshot-dir", datadir_child("/data/meili", "snapshots")),
        ] {
            let Some(at) = args.iter().position(|a| a == flag) else {
                panic!("{flag} must be passed explicitly")
            };
            assert_eq!(args.get(at + 1).map(String::as_str), Some(expected.as_str()));
        }
    }

    #[test]
    fn sql_engines_are_databases_and_need_init() {
        for id in ["mysql", "mariadb", "postgres"] {
            let d = reg().get(id).unwrap();
            assert_eq!(d.kind(), ServiceKind::Database);
            assert!(d.needs_init(), "{id} should need init");
            assert!(d.as_database().is_some());
        }
    }

    #[test]
    fn init_binary_matches_needs_init() {
        assert_eq!(reg().get("redis").unwrap().init_binary(), None);
        assert_eq!(reg().get("mysql").unwrap().init_binary(), Some("mysqld"));
        assert_eq!(
            reg().get("mariadb").unwrap().init_binary(),
            Some("mariadb-install-db")
        );
        assert_eq!(reg().get("postgres").unwrap().init_binary(), Some("initdb"));
        for d in reg().iter() {
            assert_eq!(d.needs_init(), d.init_binary().is_some(), "{}", d.id());
        }
    }

    #[test]
    fn only_postgres_pins_datadir_to_major() {
        assert_eq!(
            reg().get("postgres").unwrap().datadir_scope(),
            DatadirScope::Major
        );
        assert_eq!(
            reg().get("meilisearch").unwrap().datadir_scope(),
            DatadirScope::Version
        );
        for id in ["redis", "mysql", "mariadb"] {
            assert_eq!(reg().get(id).unwrap().datadir_scope(), DatadirScope::Shared);
        }
    }

    #[test]
    fn only_postgres_injects_geo_data() {
        assert!(reg().get("postgres").unwrap().injects_geo_data());
        for id in ["redis", "mysql", "mariadb"] {
            assert!(!reg().get(id).unwrap().injects_geo_data());
        }
    }

    #[test]
    fn only_postgres_preloads_bundled_extensions() {
        assert!(reg().get("postgres").unwrap().preloads_bundled_extensions());
        for id in ["redis", "mysql", "mariadb"] {
            assert!(!reg().get(id).unwrap().preloads_bundled_extensions());
        }
    }

    #[test]
    fn plan_launch_redis_passes_only_the_config_path() {
        let program = std::path::Path::new("/b/valkey-server");
        let config = std::path::Path::new("/c/redis.conf");
        let datadir = std::path::Path::new("/d");
        let log = std::path::Path::new("/l/redis.log");
        let ctx = LaunchContext {
            port: 6379,
            program,
            config_path: config,
            datadir,
            log_path: log,
            geo_env: &[],
            cwd: None,
        };
        let plan = Redis.plan_launch(&ctx).unwrap();
        assert_eq!(plan.command.get_program(), program.as_os_str());
        let args: Vec<_> = plan.command.get_args().collect();
        assert_eq!(args, vec![config.as_os_str()]);
        assert!(plan.capture_output_to_log);
        assert_eq!(Redis.stop_protocol(), StopProtocol::GroupTerm);
    }

    #[test]
    fn override_capable_engines_capture_output_to_the_instance_log() {
        let ctx = LaunchContext {
            port: 3306,
            program: std::path::Path::new("/b/server"),
            config_path: std::path::Path::new("/c/service.conf"),
            datadir: std::path::Path::new("/d"),
            log_path: std::path::Path::new("/l/service.log"),
            geo_env: &[],
            cwd: None,
        };
        for id in ["redis", "mysql", "mariadb", "postgres"] {
            let def = reg().get(id).unwrap();
            assert!(def.override_capability().is_some(), "{id} capability");
            assert!(
                def.plan_launch(&ctx).unwrap().capture_output_to_log,
                "{id} must capture output"
            );
        }
    }

    #[test]
    fn plan_launch_mysql_passes_defaults_file_first() {
        let ctx = LaunchContext {
            port: 3306,
            program: std::path::Path::new("/b/mysqld"),
            config_path: std::path::Path::new("/c/my.cnf"),
            datadir: std::path::Path::new("/d"),
            log_path: std::path::Path::new("/l/mysql.log"),
            geo_env: &[],
            cwd: None,
        };
        let plan = MySql.plan_launch(&ctx).unwrap();
        let args: Vec<_> = plan
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.len(), 1);
        assert!(args[0].starts_with("--defaults-file="), "got: {args:?}");
        assert!(args[0].contains("my.cnf"));
    }

    #[test]
    fn plan_launch_postgres_sets_datadir_and_captures_output() {
        let ctx = LaunchContext {
            port: 5432,
            program: std::path::Path::new("/b/postgres"),
            config_path: std::path::Path::new("/c/postgresql.conf"),
            datadir: std::path::Path::new("/d/data-16"),
            log_path: std::path::Path::new("/l/pg.log"),
            geo_env: &[],
            cwd: None,
        };
        let plan = Postgres.plan_launch(&ctx).unwrap();
        let args: Vec<_> = plan
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "-D");
        assert_eq!(args[1], "/d/data-16");
        assert_eq!(args[2], "-c");
        assert!(args[3].starts_with("config_file="));
        assert!(plan.capture_output_to_log);
        assert_eq!(Postgres.stop_protocol(), StopProtocol::MasterInterrupt);
    }

    #[test]
    fn plan_launch_layers_geo_env() {
        let env = vec![
            (OsString::from("PROJ_DATA"), OsString::from("/i/share/proj")),
            (OsString::from("GDAL_DATA"), OsString::from("/i/share/gdal")),
        ];
        let ctx = LaunchContext {
            port: 5432,
            program: std::path::Path::new("/b/postgres"),
            config_path: std::path::Path::new("/c/postgresql.conf"),
            datadir: std::path::Path::new("/d"),
            log_path: std::path::Path::new("/l/pg.log"),
            geo_env: &env,
            cwd: None,
        };
        let plan = Postgres.plan_launch(&ctx).unwrap();
        let got: std::collections::BTreeMap<_, _> = plan
            .command
            .get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_owned(), v.to_owned())))
            .collect();
        assert_eq!(
            got.get(std::ffi::OsStr::new("PROJ_DATA"))
                .map(std::ffi::OsString::as_os_str),
            Some(std::ffi::OsStr::new("/i/share/proj"))
        );
    }

    #[test]
    fn init_args_and_is_initialized_match_engine_layout() {
        let staging = std::path::Path::new("/x/staging");
        let mysql = reg().get("mysql").unwrap();
        let m_args: Vec<String> = mysql
            .init_args(staging)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            m_args,
            vec![
                "--no-defaults",
                "--initialize-insecure",
                "--datadir=/x/staging"
            ]
        );

        let maria = reg().get("mariadb").unwrap();
        let ma_args: Vec<String> = maria
            .init_args(staging)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(ma_args[0], "--no-defaults");
        assert_eq!(ma_args[1], "--basedir=.");

        let pg = reg().get("postgres").unwrap();
        let pg_args: Vec<String> = pg
            .init_args(staging)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(pg_args[0], "-D");
        assert_eq!(pg_args[1], "/x/staging");

        assert!(reg().get("redis").unwrap().init_args(staging).is_empty());
    }

    #[test]
    fn render_config_embeds_port_for_config_backed_engines() {
        let datadir = std::path::Path::new("/d");
        let socket = std::path::Path::new("/s/x.sock");
        let log = std::path::Path::new("/l/x.log");
        let init = std::path::Path::new("/i/x-init.sql");
        for id in ["redis", "mysql", "mariadb", "postgres"] {
            let d = reg().get(id).unwrap();
            let rendered = d
                .render_config(6543, datadir, socket, log, init, &[])
                .unwrap();
            assert!(rendered.contains("6543"), "{id} config missing port");
        }
    }

    #[test]
    fn override_capability_is_some_exactly_for_the_config_backed_types() {
        let capable = ["redis", "mysql", "mariadb", "postgres"];
        let datadir = std::path::Path::new("/d");
        let socket = std::path::Path::new("/s/x.sock");
        let log = std::path::Path::new("/l/x.log");
        let init = std::path::Path::new("/i/x-init.sql");
        for d in reg().iter() {
            let want = capable.contains(&d.id());
            assert_eq!(d.override_capability().is_some(), want, "{}", d.id());
            assert_eq!(
                d.render_config(6543, datadir, socket, log, init, &[])
                    .is_some(),
                want,
                "{}",
                d.id()
            );
        }
    }

    #[test]
    fn override_capability_reports_each_engine_dialect() {
        let cases = [
            ("mysql", OverrideDialect::MyCnf),
            ("mariadb", OverrideDialect::MyCnf),
            ("postgres", OverrideDialect::PostgresConf),
            ("redis", OverrideDialect::RedisConf),
        ];
        for (id, dialect) in cases {
            assert_eq!(
                reg().get(id).unwrap().override_capability(),
                Some(dialect),
                "{id}"
            );
        }
        assert!(reg().get("reverb").unwrap().override_capability().is_none());
    }
}
