use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::{anyhow, Result};
use chrono::Utc;
use futures_util::future::join_all;
use kaarrot_core::{DbEngine, LogLevel, LogLine};
use kaarrot_ipc::Event;
use sqlx::{Row, SqlitePool};

use super::db_port::DbPort;
use super::ports::describe_port_blockers;
use super::watchdog::{Supervised, Watchdog};
use super::{
    ApacheManager, MailpitManager, MariadbManager, MysqlManager, NginxManager, PhpManager,
    PostgresManager, RedisManager, ServiceStatus,
};
use kaarrot_platform::ctx::Ctx;

async fn required_php(db: &SqlitePool) -> HashSet<String> {
    let mut required = HashSet::new();

    match sqlx::query("SELECT DISTINCT php_version FROM projects")
        .fetch_all(db)
        .await
    {
        Ok(rows) => required.extend(
            rows.iter()
                .map(|r| r.get::<String, _>("php_version"))
                .filter(|v| !v.is_empty()),
        ),
        Err(e) => tracing::warn!("could not read which PHP versions projects use: {e}"),
    }

    if let Ok(Some(active)) = kaarrot_db::sqlite::settings::get(db, "active_php_version").await {
        if !active.is_empty() {
            required.insert(active);
        }
    }
    required
}

fn derived_service_guard(name: &str) -> Result<()> {
    if name == "php" {
        return Err(anyhow!(
            "PHP starts and stops with the web servers that use it — start or stop Apache or Nginx instead"
        ));
    }
    Ok(())
}

fn peer_web_server(name: &str) -> Option<&'static str> {
    match name {
        "apache" => Some("nginx"),
        "nginx" => Some("apache"),
        _ => None,
    }
}

fn movable_db(name: &str) -> Option<DbEngine> {
    match name {
        "mariadb" => Some(DbEngine::Mariadb),
        "postgres" => Some(DbEngine::Postgres),
        _ => None,
    }
}

struct PortMove {
    from: u16,
    to: u16,
    holder: String,
}

fn port_moved_message(engine: DbEngine, moved: &PortMove) -> String {
    let PortMove { from, to, holder } = moved;
    let holder = if holder.is_empty() { "another program" } else { holder.as_str() };
    let label = engine.label();
    format!(
        "Port {from} is in use by {holder}, so Kaarrot's {label} listens on port {to} instead \
         and keeps it from now on. Kaarrot points projects at {to}; a .env that still says \
         DB_PORT={from} reaches the other server."
    )
}

const SUPERVISED: [&str; 7] = [
    "nginx", "apache", "mailpit", "mysql", "mariadb", "postgres", "redis",
];

pub struct Orchestrator {
    pub apache: Arc<ApacheManager>,
    pub nginx: Arc<NginxManager>,
    pub mysql: Arc<MysqlManager>,
    pub mariadb: Arc<MariadbManager>,
    pub postgres: Arc<PostgresManager>,
    pub php: Arc<PhpManager>,
    pub redis: Arc<RedisManager>,
    pub mailpit: Arc<MailpitManager>,
    watchdog: Watchdog,
    db: OnceLock<SqlitePool>,
    web_lifecycle: tokio::sync::Mutex<()>,
}

impl Default for Orchestrator {
    fn default() -> Self {
        Self::new()
    }
}

impl Orchestrator {
    pub fn new() -> Self {
        Self {
            apache: Arc::new(ApacheManager::new()),
            nginx: Arc::new(NginxManager::new()),
            mysql: Arc::new(MysqlManager::new()),
            mariadb: Arc::new(MariadbManager::new()),
            postgres: Arc::new(PostgresManager::new()),
            php: Arc::new(PhpManager::new()),
            redis: Arc::new(RedisManager::new()),
            mailpit: Arc::new(MailpitManager::new()),
            watchdog: Watchdog::new(),
            db: OnceLock::new(),
            web_lifecycle: tokio::sync::Mutex::new(()),
        }
    }

    fn db_port_state(&self, engine: DbEngine) -> Option<&DbPort> {
        match engine {
            DbEngine::Mysql => None,
            DbEngine::Mariadb => Some(self.mariadb.port_state()),
            DbEngine::Postgres => Some(self.postgres.port_state()),
        }
    }

    #[must_use]
    pub fn db_port(&self, engine: DbEngine) -> u16 {
        self.db_port_state(engine)
            .map_or_else(|| engine.default_port(), DbPort::get)
    }

    async fn choose_db_port(&self, engine: DbEngine) -> Option<PortMove> {
        let state = self.db_port_state(engine)?;
        if state.is_settled() || !self.is_installed(engine.as_str()).await {
            return None;
        }
        let reserved: BTreeSet<u16> = DbEngine::ALL
            .into_iter()
            .filter(|&other| other != engine)
            .map(|other| self.db_port(other))
            .collect();
        let chosen = match engine {
            DbEngine::Mariadb => self.mariadb.first_start_port(&reserved).await,
            DbEngine::Postgres => self.postgres.first_start_port(&reserved).await,
            DbEngine::Mysql => None,
        };
        let from = state.default_port();
        let to = chosen.unwrap_or(from);
        state.propose(to);
        (to != from).then(|| PortMove {
            from,
            to,
            holder: describe_port_blockers("127.0.0.1", from),
        })
    }

    async fn settle_db_port(&self, ctx: &Ctx, engine: DbEngine, moved: Option<PortMove>) {
        let Some(state) = self.db_port_state(engine) else {
            return;
        };
        if state.is_settled() {
            return;
        }
        let port = state.get();
        state.settle(port);
        if let Some(db) = self.db.get() {
            if let Err(e) = kaarrot_db::sqlite::settings::set_db_port(db, engine, port).await {
                tracing::warn!("could not remember {}'s port {port}: {e:#}", engine.label());
            }
        }
        if engine == DbEngine::Mariadb {
            self.apache.set_mariadb_port(port);
            if let Err(e) = self.apache.prepare_phpmyadmin().await {
                tracing::warn!("could not point phpMyAdmin at MariaDB's port {port}: {e:#}");
            }
        }
        if let Some(moved) = moved {
            let message = port_moved_message(engine, &moved);
            tracing::info!("{message}");
            ctx.emit(Event::ServiceLog(LogLine {
                service: engine.as_str().into(),
                level: LogLevel::Warn,
                message,
                timestamp: Utc::now().to_rfc3339(),
            }));
        }
    }

    fn supervisable(&self, name: &str) -> Option<Arc<dyn Supervised>> {
        match name {
            "apache" => Some(Arc::clone(&self.apache) as Arc<dyn Supervised>),
            "nginx" => Some(Arc::clone(&self.nginx) as Arc<dyn Supervised>),
            "mysql" => Some(Arc::clone(&self.mysql) as Arc<dyn Supervised>),
            "mariadb" => Some(Arc::clone(&self.mariadb) as Arc<dyn Supervised>),
            "postgres" => Some(Arc::clone(&self.postgres) as Arc<dyn Supervised>),
            "redis" => Some(Arc::clone(&self.redis) as Arc<dyn Supervised>),
            "mailpit" => Some(Arc::clone(&self.mailpit) as Arc<dyn Supervised>),
            _ => None,
        }
    }

    pub async fn register_install(&self, binary_name: &str, install_path: &str) {
        let path = PathBuf::from(install_path);
        match binary_name {
            "apache" => self.apache.set_install_root(path).await,
            "nginx" => self.nginx.set_install_root(path).await,
            "mysql" => self.mysql.set_install_root(path).await,
            "mariadb" => self.mariadb.set_install_root(path).await,
            "postgres" => self.postgres.set_install_root(path).await,
            n if n.starts_with("php-") => {
                self.php.set_install_root(path.clone()).await;
                if let Some(version) = n.strip_prefix("php-") {
                    self.php.register_version(version.to_string(), path).await;
                }
            }
            "redis" => self.redis.set_install_root(path).await,
            "mailpit" => self.mailpit.set_install_root(path).await,
            "phpmyadmin" => self.apache.set_phpmyadmin_root(path).await,
            _ => {}
        }
    }

    pub async fn unregister_install(&self, binary_name: &str) {
        match binary_name {
            "apache" => self.apache.clear_install_root().await,
            "nginx" => self.nginx.clear_install_root().await,
            "mysql" => self.mysql.clear_install_root().await,
            "mariadb" => self.mariadb.clear_install_root().await,
            "postgres" => self.postgres.clear_install_root().await,
            "redis" => self.redis.clear_install_root().await,
            "phpmyadmin" => self.apache.clear_phpmyadmin_root().await,
            n => {
                if let Some(version) = n.strip_prefix("php-") {
                    self.php.forget_version(version).await;
                }
            }
        }
    }

    pub async fn hydrate_from_db(&self, db: &SqlitePool) -> Result<()> {
        let _ = self.db.set(db.clone());
        for engine in DbEngine::ALL {
            let Some(state) = self.db_port_state(engine) else {
                continue;
            };
            match kaarrot_db::sqlite::settings::db_port(db, engine).await {
                Ok(Some(port)) => state.settle(port),
                Ok(None) => {}
                Err(e) => tracing::warn!("could not read {}'s port: {e:#}", engine.label()),
            }
        }
        self.apache.set_mariadb_port(self.mariadb.port());

        let rows = sqlx::query("SELECT name, install_path FROM binaries")
            .fetch_all(db)
            .await?;
        for r in rows {
            let name: String = r.get("name");
            let path: String = r.get("install_path");
            self.register_install(&name, &path).await;
        }

        let choice = kaarrot_db::sqlite::settings::get(db, "php_pool_manager")
            .await
            .unwrap_or_default();
        self.php
            .set_pool_manager_enabled(choice.as_deref() != Some("builtin"))
            .await;

        self.php.set_required_versions(required_php(db).await).await;

        Ok(())
    }

    pub async fn start(&self, ctx: &Ctx, name: &str) -> Result<ServiceStatus> {
        let db_engine = movable_db(name);
        let moved = match db_engine {
            Some(engine) => self.choose_db_port(engine).await,
            None => None,
        };
        let status = match name {
            "apache" => self.apache.start(ctx).await,
            "nginx" => self.nginx.start(ctx).await,
            "mysql" => self.mysql.start(ctx).await,
            "mariadb" => self.mariadb.start(ctx).await,
            "postgres" => self.postgres.start(ctx).await,
            "php" => self.php.start(ctx).await,
            "redis" => self.redis.start(ctx).await,
            "mailpit" => self.mailpit.start(ctx).await,
            other => Err(anyhow!("Unknown service: {other}")),
        }?;

        if status.running {
            if let Some(engine) = db_engine {
                self.settle_db_port(ctx, engine, moved).await;
            }
            if let Some(svc) = self.supervisable(name) {
                self.watchdog.arm(ctx, svc).await;
            }
        }
        Ok(status)
    }

    pub async fn stop(&self, name: &str) -> Result<ServiceStatus> {
        self.watchdog.disarm(name).await;
        match name {
            "apache" => self.apache.stop().await,
            "nginx" => self.nginx.stop().await,
            "mysql" => self.mysql.stop().await,
            "mariadb" => self.mariadb.stop().await,
            "postgres" => self.postgres.stop().await,
            "php" => self.php.stop().await,
            "redis" => self.redis.stop().await,
            "mailpit" => self.mailpit.stop().await,
            other => Err(anyhow!("Unknown service: {other}")),
        }
    }

    pub async fn start_service(&self, ctx: &Ctx, name: &str) -> Result<ServiceStatus> {
        derived_service_guard(name)?;
        if peer_web_server(name).is_none() {
            return self.start(ctx, name).await;
        }
        let _web = self.web_lifecycle.lock().await;
        self.ensure_php(ctx).await;
        self.start(ctx, name).await
    }

    pub async fn stop_service(&self, ctx: &Ctx, name: &str) -> Result<ServiceStatus> {
        derived_service_guard(name)?;
        let Some(peer) = peer_web_server(name) else {
            return self.stop(name).await;
        };
        let _web = self.web_lifecycle.lock().await;
        let status = self.stop(name).await?;
        self.release_php(ctx, peer).await;
        Ok(status)
    }

    pub async fn restart_service(&self, ctx: &Ctx, name: &str) -> Result<ServiceStatus> {
        if name == "php" {
            let status = self.php.status().await?;
            if !status.running {
                return Ok(status);
            }
            let _ = self.stop("php").await;
            return self.start(ctx, "php").await;
        }
        if peer_web_server(name).is_none() {
            let _ = self.stop(name).await;
            return self.start_service(ctx, name).await;
        }
        let _web = self.web_lifecycle.lock().await;
        let _ = self.stop(name).await;
        self.ensure_php(ctx).await;
        self.start(ctx, name).await
    }

    async fn ensure_php(&self, ctx: &Ctx) {
        if !self.php.is_installed().await {
            return;
        }
        match self.php.status().await {
            Ok(s) if s.running => return,
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("Could not read PHP status before starting a web server: {e}");
                return;
            }
        }
        match self.start(ctx, "php").await {
            Ok(s) => ctx.emit(Event::ServiceStarted(s)),
            Err(e) => tracing::warn!("PHP did not start alongside the web server: {e}"),
        }
    }

    async fn release_php(&self, ctx: &Ctx, peer: &str) {
        if self
            .status_for(peer)
            .await
            .map(|s| s.running)
            .unwrap_or(false)
        {
            return;
        }
        match self.stop("php").await {
            Ok(s) => ctx.emit(Event::ServiceStopped(s)),
            Err(e) => tracing::warn!("PHP did not stop with the last web server: {e}"),
        }
    }

    pub async fn status_all(&self) -> Result<Vec<ServiceStatus>> {
        let mut statuses = vec![
            self.apache.status().await?,
            self.nginx.status().await?,
            self.mysql.status().await?,
            self.mariadb.status().await?,
            self.postgres.status().await?,
            self.php.status().await?,
            self.redis.status().await?,
            self.mailpit.status().await?,
        ];
        let stopped_ports: Vec<u16> = statuses
            .iter()
            .filter(|s| !s.running)
            .filter_map(|s| s.port)
            .collect();
        let taken = crate::ports::ports_in_use("127.0.0.1", &stopped_ports);
        for s in &mut statuses {
            if !s.running && s.port.is_some_and(|p| taken.contains(&p)) {
                s.conflict = true;
            }
        }
        for s in &mut statuses {
            let unsettled = movable_db(&s.name)
                .and_then(|engine| self.db_port_state(engine))
                .is_some_and(|port| !port.is_settled());
            if unsettled {
                s.conflict = false;
            }
        }
        super::enrich_memory(&mut statuses);
        Ok(statuses)
    }

    async fn status_for(&self, name: &str) -> Result<ServiceStatus> {
        match name {
            "apache" => self.apache.status().await,
            "nginx" => self.nginx.status().await,
            "mysql" => self.mysql.status().await,
            "mariadb" => self.mariadb.status().await,
            "postgres" => self.postgres.status().await,
            "php" => self.php.status().await,
            "redis" => self.redis.status().await,
            "mailpit" => self.mailpit.status().await,
            other => Err(anyhow!("Unknown service: {other}")),
        }
    }

    async fn is_installed(&self, name: &str) -> bool {
        match name {
            "apache" => self.apache.is_installed().await,
            "nginx" => self.nginx.is_installed().await,
            "mysql" => self.mysql.is_installed().await,
            "mariadb" => self.mariadb.is_installed().await,
            "postgres" => self.postgres.is_installed().await,
            "php" => self.php.is_installed().await,
            "redis" => self.redis.is_installed().await,
            "mailpit" => self.mailpit.is_installed().await,
            _ => false,
        }
    }

    pub async fn start_all(&self, ctx: &Ctx) -> (Vec<ServiceStatus>, Vec<(String, String)>) {
        let tiers: [&[&str]; 2] = [
            &["mysql", "mariadb", "postgres", "mailpit", "php"],
            &["apache", "nginx"],
        ];
        let mut statuses = Vec::new();
        let mut errors = Vec::new();
        let _web = self.web_lifecycle.lock().await;

        for tier in tiers {
            let attempts = tier.iter().map(|&name| async move {
                if !self.is_installed(name).await {
                    return None;
                }
                let outcome = match self.status_for(name).await {
                    Ok(s) if s.running => Ok(s),
                    Ok(_) => self.start(ctx, name).await.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                if let Ok(s) = &outcome {
                    if s.running {
                        if let Some(engine) = movable_db(name) {
                            self.settle_db_port(ctx, engine, None).await;
                        }
                        if let Some(svc) = self.supervisable(name) {
                            self.watchdog.arm(ctx, svc).await;
                        }
                    }
                    ctx.emit(Event::ServiceStarted(s.clone()));
                }
                Some(outcome.map_err(|message| (name.to_string(), message)))
            });
            for outcome in join_all(attempts).await.into_iter().flatten() {
                match outcome {
                    Ok(s) => statuses.push(s),
                    Err(e) => errors.push(e),
                }
            }
        }

        (statuses, errors)
    }

    pub async fn stop_all(&self, ctx: &Ctx) -> (Vec<ServiceStatus>, Vec<(String, String)>) {
        for name in SUPERVISED {
            self.watchdog.disarm(name).await;
        }

        let tiers: [&[&str]; 2] = [
            &["nginx", "apache"],
            &["php", "mailpit", "mysql", "mariadb", "postgres"],
        ];
        let mut statuses = Vec::new();
        let mut errors = Vec::new();
        let _web = self.web_lifecycle.lock().await;

        for tier in tiers {
            let attempts = tier.iter().map(|&name| async move {
                if !self.is_installed(name).await {
                    return None;
                }
                match self.status_for(name).await {
                    Ok(s) if !s.running => None,
                    Ok(_) => Some(match self.stop(name).await {
                        Ok(s) => {
                            ctx.emit(Event::ServiceStopped(s.clone()));
                            Ok(s)
                        }
                        Err(e) => Err((name.to_string(), e.to_string())),
                    }),
                    Err(e) => Some(Err((name.to_string(), e.to_string()))),
                }
            });
            for outcome in join_all(attempts).await.into_iter().flatten() {
                match outcome {
                    Ok(s) => statuses.push(s),
                    Err(e) => errors.push(e),
                }
            }
        }

        (statuses, errors)
    }

    pub async fn check_web_config(&self, ctx: &Ctx, name: &str) -> Result<()> {
        match name {
            "apache" => self.apache.validate_config(ctx).await.map(|_| ()),
            "nginx" => self.nginx.validate_config(ctx).await,
            other => Err(anyhow!("Not a web server: {other}")),
        }
    }

    pub async fn reload_if_running(&self, ctx: &Ctx, name: &str) -> Result<()> {
        let status = match name {
            "apache" => self.apache.status().await?,
            "nginx" => self.nginx.status().await?,
            other => return Err(anyhow!("Not a web server: {other}")),
        };
        if !status.running {
            return Ok(());
        }

        if name == "nginx" {
            if let Err(e) = self.nginx.validate_config(ctx).await {
                tracing::warn!("Nginx reload aborted (config invalid): {e}");
                return Err(e);
            }
            if self.nginx.reload(ctx).await.is_ok() {
                return Ok(());
            }
            tracing::warn!("Nginx reload failed, falling back to stop/start");
        }

        if name == "apache" {
            if let Err(e) = self.apache.validate_config(ctx).await {
                tracing::warn!("Apache reload aborted (config invalid): {e}");
                return Err(e);
            }
        }

        let _ = self.stop(name).await;
        if let Err(e) = self.start(ctx, name).await {
            tracing::warn!("Web server `{name}` did not restart after reload: {e}");
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::{peer_web_server, required_php};
    use anyhow::Result;
    use kaarrot_core::{DbEngine, LogLevel};
    use sqlx::SqlitePool;
    use std::sync::Arc;

    #[tokio::test]
    async fn restarting_php_that_is_not_running_leaves_it_stopped_without_an_error() {
        use std::sync::Arc;

        use kaarrot_platform::ctx::{Ctx, NullSink};

        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(dir.path().to_path_buf(), None, Arc::new(NullSink));
        let orchestrator = super::Orchestrator::new();
        let status = orchestrator.restart_service(&ctx, "php").await.unwrap();
        assert_eq!(status.name, "php");
        assert!(!status.running);
        assert!(orchestrator.start_service(&ctx, "php").await.is_err());
    }

    #[tokio::test]
    async fn web_server_calls_never_wait_on_their_own_lock() {
        use std::{sync::Arc, time::Duration};

        use kaarrot_platform::ctx::{Ctx, NullSink};

        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_dirs(dir.path().to_path_buf(), None, Arc::new(NullSink));
        let orchestrator = super::Orchestrator::new();
        let all = async {
            let _ = orchestrator.start_service(&ctx, "nginx").await;
            let _ = orchestrator.restart_service(&ctx, "nginx").await;
            let _ = orchestrator.stop_service(&ctx, "nginx").await;
            let _ = orchestrator.start_all(&ctx).await;
            let _ = orchestrator.stop_all(&ctx).await;
        };
        tokio::time::timeout(Duration::from_secs(20), all).await.unwrap();
    }

    async fn memory_db() -> Result<SqlitePool> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        kaarrot_db::sqlite::MIGRATOR.run(&pool).await?;
        Ok(pool)
    }

    async fn add_project(db: &SqlitePool, name: &str, php: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, 1, '', '')",
        )
        .bind(name)
        .bind(name)
        .bind(format!("{name}.test"))
        .bind(php)
        .bind(format!("C:/sites/{name}"))
        .execute(db)
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn only_versions_projects_use_are_required() -> Result<()> {
        let db = memory_db().await?;
        add_project(&db, "shop", "8.1").await?;
        add_project(&db, "blog", "8.3").await?;
        add_project(&db, "docs", "8.3").await?;

        let required = required_php(&db).await;

        assert_eq!(required.len(), 2);
        assert!(required.contains("8.1"));
        assert!(required.contains("8.3"));
        Ok(())
    }

    #[tokio::test]
    async fn the_active_default_is_always_required() -> Result<()> {
        let db = memory_db().await?;
        kaarrot_db::sqlite::settings::set(&db, "active_php_version", "8.4").await?;
        add_project(&db, "shop", "8.1").await?;

        let required = required_php(&db).await;

        assert!(required.contains("8.4"));
        assert!(required.contains("8.1"));
        Ok(())
    }

    #[tokio::test]
    async fn no_projects_and_no_default_requires_nothing() -> Result<()> {
        let db = memory_db().await?;
        assert!(required_php(&db).await.is_empty());
        Ok(())
    }

    #[test]
    fn php_has_no_manual_start_or_stop() {
        let err = super::derived_service_guard("php").unwrap_err().to_string();
        assert!(err.contains("Apache"), "the error must say what to do instead");

        for name in ["apache", "nginx", "mysql", "mariadb", "postgres", "redis", "mailpit"] {
            assert!(
                super::derived_service_guard(name).is_ok(),
                "{name} is still started and stopped by hand"
            );
        }
    }

    #[test]
    fn php_is_never_put_under_restart_supervision() {
        let o = super::Orchestrator::new();
        assert!(o.supervisable("php").is_none());
        assert!(o.supervisable("bogus").is_none());
        for name in super::SUPERVISED {
            assert!(
                o.supervisable(name).is_some(),
                "{name} is listed as supervised but has no adapter"
            );
        }
    }

    #[tokio::test]
    async fn every_stoppable_service_is_also_disarmable() {
        let o = super::Orchestrator::new();
        for name in ["nginx", "apache", "mailpit", "mysql", "mariadb", "postgres", "redis"] {
            assert!(
                super::SUPERVISED.contains(&name),
                "{name} can be stopped but would never be disarmed"
            );
        }
        for name in super::SUPERVISED {
            o.watchdog.disarm(name).await;
        }
    }

    #[tokio::test]
    async fn stop_disarms_even_when_the_service_was_never_installed() {
        let o = super::Orchestrator::new();
        let ctx = kaarrot_platform::ctx::Ctx::with_dirs(
            std::env::temp_dir().join("kaarrot-orchestrator-test"),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        );
        assert!(o.start(&ctx, "redis").await.is_err());
        assert!(!o.watchdog.is_armed("redis").await);
        assert!(o.stop("redis").await.is_ok());
        assert!(!o.watchdog.is_armed("redis").await);
    }

    #[tokio::test]
    async fn every_database_server_has_a_status_row() {
        let o = super::Orchestrator::new();
        let rows = o.status_all().await.unwrap();
        for (name, port) in [("mysql", 3306), ("mariadb", 3307), ("postgres", 5432)] {
            let row = rows.iter().find(|s| s.name == name).unwrap();
            assert_eq!(row.port, Some(port), "{name}");
            assert!(!o.is_installed(name).await, "{name} is not installed in a fresh engine");
        }
    }

    #[tokio::test]
    async fn stored_ports_reach_every_consumer() -> Result<()> {
        let db = memory_db().await?;
        kaarrot_db::sqlite::settings::set_db_port(&db, DbEngine::Postgres, 5433).await?;
        kaarrot_db::sqlite::settings::set_db_port(&db, DbEngine::Mariadb, 3308).await?;
        let o = super::Orchestrator::new();
        o.hydrate_from_db(&db).await?;

        assert_eq!(o.db_port(DbEngine::Mysql), 3306);
        assert_eq!(o.db_port(DbEngine::Mariadb), 3308);
        assert_eq!(o.db_port(DbEngine::Postgres), 5433);
        assert_eq!(o.mariadb.port(), 3308);
        assert_eq!(o.postgres.port(), 5433);
        assert!(o.postgres.port_state().is_settled());
        let rows = o.status_all().await?;
        for (name, port) in [("mysql", 3306), ("mariadb", 3308), ("postgres", 5433)] {
            let row = rows.iter().find(|s| s.name == name).unwrap();
            assert_eq!(row.port, Some(port), "{name}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn without_a_stored_port_the_default_is_used_and_unsettled() -> Result<()> {
        let db = memory_db().await?;
        let o = super::Orchestrator::new();
        o.hydrate_from_db(&db).await?;
        assert_eq!(o.db_port(DbEngine::Mariadb), 3307);
        assert_eq!(o.db_port(DbEngine::Postgres), 5432);
        assert!(!o.mariadb.port_state().is_settled());
        assert!(!o.postgres.port_state().is_settled());
        Ok(())
    }

    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<kaarrot_ipc::Event>>);

    impl kaarrot_platform::ctx::EventSink for Recorder {
        fn emit(&self, event: kaarrot_ipc::Event) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn warnings(sink: &Recorder) -> Vec<String> {
        sink.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                kaarrot_ipc::Event::ServiceLog(l) if l.level == LogLevel::Warn => {
                    Some(l.message.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_moved_port_is_remembered_and_told_once() -> Result<()> {
        let db = memory_db().await?;
        let o = super::Orchestrator::new();
        o.hydrate_from_db(&db).await?;
        let sink = Arc::new(Recorder::default());
        let ctx = kaarrot_platform::ctx::Ctx::with_dirs(std::env::temp_dir(), None, sink.clone());

        o.postgres.port_state().propose(5433);
        let moved = super::PortMove { from: 5432, to: 5433, holder: "postgres.exe (PID 4120)".into() };
        o.settle_db_port(&ctx, DbEngine::Postgres, Some(moved)).await;

        assert_eq!(
            kaarrot_db::sqlite::settings::db_port(&db, DbEngine::Postgres).await?,
            Some(5433)
        );
        assert!(o.postgres.port_state().is_settled());
        let told = warnings(&sink);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("postgres.exe (PID 4120)") && told[0].contains("5433"), "{told:?}");

        let again = super::PortMove { from: 5432, to: 5434, holder: String::new() };
        o.settle_db_port(&ctx, DbEngine::Postgres, Some(again)).await;
        assert_eq!(warnings(&sink).len(), 1);
        assert_eq!(o.db_port(DbEngine::Postgres), 5433);

        o.settle_db_port(&ctx, DbEngine::Mariadb, None).await;
        assert_eq!(
            kaarrot_db::sqlite::settings::db_port(&db, DbEngine::Mariadb).await?,
            Some(3307)
        );
        assert_eq!(warnings(&sink).len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn only_a_settled_port_can_conflict() -> Result<()> {
        let held = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = held.local_addr()?.port();
        let o = super::Orchestrator::new();
        let conflict = |rows: &[super::ServiceStatus]| {
            rows.iter().find(|s| s.name == "postgres").map(|s| s.conflict)
        };

        o.postgres.port_state().propose(port);
        assert_eq!(conflict(&o.status_all().await?), Some(false));
        o.postgres.port_state().settle(port);
        assert_eq!(conflict(&o.status_all().await?), Some(true));
        Ok(())
    }

    #[test]
    fn the_move_message_names_both_ports_and_the_holder() {
        let moved = super::PortMove { from: 3307, to: 3308, holder: String::new() };
        let text = super::port_moved_message(DbEngine::Mariadb, &moved);
        assert!(text.contains("another program"), "{text}");
        assert!(text.contains("MariaDB") && text.contains("3308") && text.contains("DB_PORT=3307"), "{text}");
    }

    #[test]
    fn only_web_servers_carry_the_php_dependency() {
        assert_eq!(peer_web_server("apache"), Some("nginx"));
        assert_eq!(peer_web_server("nginx"), Some("apache"));
        for name in ["php", "mysql", "mariadb", "postgres", "redis", "mailpit", "bogus"] {
            assert_eq!(peer_web_server(name), None, "{name} must not cascade");
        }
    }
}
