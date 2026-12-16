use std::path::Path;

use async_trait::async_trait;

use kaarrot_core::{DbEngine, LaravelSetupOptions, WordPressSetupOptions, WorkerKind};
use kaarrot_ipc::event::ProjectWarning;
use kaarrot_ipc::Event;
use kaarrot_platform::ctx::Ctx;
use kaarrot_vhost::{apache as vhost_apache, hosts, nginx as vhost_nginx};

use kaarrot_apps as apps;
use kaarrot_db::mysql::{self as db_mysql, MyServer};
use kaarrot_php as php;
use kaarrot_tls::local_ca;
use kaarrot_tls::CertManager;

use crate::ProjectCtx;

pub(crate) struct TemplateRequest<'a> {
    pub app_type: &'a str,
    pub root_path: &'a Path,
    pub slug: &'a str,
    pub php_version: &'a str,
    pub wordpress: Option<&'a WordPressSetupOptions>,
    pub laravel: Option<&'a LaravelSetupOptions>,
}

pub(crate) struct AppSetupRequest<'a> {
    pub app_type: &'a str,
    pub root_path: &'a Path,
    pub slug: &'a str,
    pub domain: &'a str,
    pub php_version: &'a str,
    pub ssl_enabled: bool,
    pub created_database: Option<&'a str>,
    pub database_engine: DbEngine,
    pub wordpress: Option<&'a WordPressSetupOptions>,
}

#[derive(Default)]
pub(crate) struct AppSetupOutcome {
    pub message: Option<String>,
    pub install_status: Option<String>,
    pub admin_username: Option<String>,
    pub admin_password: Option<String>,
}

pub(crate) struct VhostRequest<'a> {
    pub domain: &'a str,
    pub aliases: &'a [String],
    pub doc_root: &'a Path,
    pub ssl: Option<(&'a str, &'a str)>,
    pub php_version: &'a str,
}

pub(crate) struct CertPaths {
    pub cert_path: String,
    pub key_path: String,
}

pub(crate) struct UrlSyncRequest<'a> {
    pub app_type: &'a str,
    pub project_root: &'a Path,
    pub doc_root: &'a Path,
    pub php_version: &'a str,
    pub domain: &'a str,
    pub ssl_enabled: bool,
}

pub(crate) enum DbCreateError {
    AlreadyExists,
    Other(String),
}

#[async_trait]
pub(crate) trait LifecycleSteps: Send + Sync {

    async fn ensure_services_for_quick_app(
        &self,
        app_type: &str,
        engine: Option<DbEngine>,
    ) -> Result<(), String>;

    async fn ensure_php_cli(&self, php_version: &str) -> Result<(), String>;

    async fn path_exists(&self, path: &Path) -> bool;

    async fn create_dir_all(&self, path: &Path) -> Result<(), String>;

    async fn remove_dir_all(&self, path: &Path) -> Result<(), String>;

    async fn install_template(&self, req: TemplateRequest<'_>) -> Result<Option<String>, String>;

    async fn run_app_setup(&self, req: AppSetupRequest<'_>) -> Result<AppSetupOutcome, String>;

    async fn sync_site_urls(&self, req: UrlSyncRequest<'_>) -> Result<(), String>;

    async fn engine_installed(&self, engine: DbEngine) -> bool;

    async fn create_database(&self, engine: DbEngine, name: &str) -> Result<(), DbCreateError>;

    async fn drop_database(&self, engine: DbEngine, name: &str) -> Result<(), String>;

    async fn existing_cert(&self, domain: &str) -> Result<Option<CertPaths>, String>;

    async fn issue_cert(&self, domain: &str) -> Result<CertPaths, String>;

    async fn remove_cert(&self, domain: &str) -> Result<(), String>;

    async fn write_vhosts(&self, req: VhostRequest<'_>) -> Result<(), String>;

    async fn remove_vhosts(&self, domain: &str) -> Result<(), String>;

    async fn add_hosts_entries(&self, hostnames: &[String]) -> Result<(), String>;

    async fn replace_hosts_entries(&self, old: &[String], new: &[String]) -> Result<(), String>;

    async fn remove_hosts_entries(&self, hostnames: &[String]) -> Result<(), String>;

    async fn restart_web_servers(&self) -> Result<(), String>;

    async fn reload_web_servers(&self);

    async fn ensure_php_running(&self, version: &str) -> Result<(), String>;

    async fn stop_workers(&self, project_id: &str) -> Vec<WorkerKind>;

    async fn resume_workers(&self, project_id: &str, kinds: &[WorkerKind]);

    async fn restart_workers(&self, project_id: &str);

    async fn forget_worker_logs(&self, project_id: &str);
}

pub(crate) struct RealSteps<'a> {
    pub ctx: Ctx,
    pub state: &'a ProjectCtx,
}

#[async_trait]
impl LifecycleSteps for RealSteps<'_> {
    async fn ensure_services_for_quick_app(
        &self,
        app_type: &str,
        engine: Option<DbEngine>,
    ) -> Result<(), String> {
        if !apps::registry::needs_running_services(app_type) {
            return Ok(());
        }

        if apps::registry::requires_composer(app_type)
            && self.state.orchestrator.php.install_root().await.is_none()
        {
            return Err(
                "PHP is not installed — install a PHP version before creating this project.".into(),
            );
        }

        let auto_db = kaarrot_db::sqlite::settings::get(&self.state.db, "auto_create_database")
            .await
            .map_err(|e| e.to_string())?;
        if let Some(engine) = engine.filter(|_| auto_db.as_deref() != Some("false")) {
            let orchestrator = &self.state.orchestrator;
            let server = match engine {
                DbEngine::Mysql => orchestrator.mysql.status().await,
                DbEngine::Mariadb => orchestrator.mariadb.status().await,
                DbEngine::Postgres => orchestrator.postgres.status().await,
            }
            .map_err(|e| e.to_string())?;
            if !server.running {
                return Err(format!(
                    "{} is not running — start it from the Services screen before creating a Quick App.",
                    engine.label()
                ));
            }
        }

        let apache = self
            .state
            .orchestrator
            .apache
            .status()
            .await
            .map_err(|e| e.to_string())?;
        if !apache.running {
            return Err(
                "Apache is not running — start it from the Services screen before creating a Quick App."
                    .into(),
            );
        }

        Ok(())
    }

    async fn ensure_php_cli(&self, php_version: &str) -> Result<(), String> {
        apps::installer::resolve_php_cli(&self.state.db, php_version)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    async fn path_exists(&self, path: &Path) -> bool {
        tokio::fs::try_exists(path).await.unwrap_or(true)
    }

    async fn create_dir_all(&self, path: &Path) -> Result<(), String> {
        tokio::fs::create_dir_all(path)
            .await
            .map_err(|e| e.to_string())
    }

    async fn remove_dir_all(&self, path: &Path) -> Result<(), String> {
        match tokio::fs::remove_dir_all(path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn install_template(&self, req: TemplateRequest<'_>) -> Result<Option<String>, String> {
        apps::install_template(
            &self.ctx,
            &self.state.db,
            req.php_version,
            req.app_type,
            req.root_path,
            req.slug,
            apps::TemplateOptions {
                wordpress: req.wordpress,
                laravel: req.laravel,
            },
        )
        .await
        .map_err(|e| e.to_string())
    }

    async fn run_app_setup(&self, req: AppSetupRequest<'_>) -> Result<AppSetupOutcome, String> {
        let Some(spec) = apps::registry::find(req.app_type) else {
            return Ok(AppSetupOutcome::default());
        };
        let setup_ctx = apps::setup::SetupContext {
            engine: self.ctx.clone(),
            db: &self.state.db,
            orchestrator: &self.state.orchestrator,
            project_root: req.root_path,
            project_slug: req.slug,
            domain: req.domain,
            php_version: req.php_version,
            ssl_enabled: req.ssl_enabled,
            created_database: req.created_database,
            database_engine: req.database_engine,
            wordpress: req.wordpress,
        };
        let result = apps::setup::run(spec, &setup_ctx)
            .await
            .map_err(|e| e.to_string())?;
        Ok(AppSetupOutcome {
            message: result.message,
            install_status: result.install_status,
            admin_username: result.admin_username,
            admin_password: result.admin_password,
        })
    }

    async fn sync_site_urls(&self, req: UrlSyncRequest<'_>) -> Result<(), String> {
        let sync = apps::setup::UrlSync {
            engine: &self.ctx,
            db: &self.state.db,
            app_type: req.app_type,
            project_root: req.project_root,
            doc_root: req.doc_root,
            php_version: req.php_version,
            domain: req.domain,
            ssl_enabled: req.ssl_enabled,
        };
        apps::setup::sync_site_urls(&sync)
            .await
            .map_err(|e| e.to_string())
    }

    async fn engine_installed(&self, engine: DbEngine) -> bool {
        let orchestrator = &self.state.orchestrator;
        match engine {
            DbEngine::Mysql => orchestrator.mysql.is_installed().await,
            DbEngine::Mariadb => orchestrator.mariadb.is_installed().await,
            DbEngine::Postgres => orchestrator.postgres.is_installed().await,
        }
    }

    async fn create_database(&self, engine: DbEngine, name: &str) -> Result<(), DbCreateError> {
        let server = my_server(engine);
        let port = self.state.orchestrator.db_port(engine);
        let result = match server {
            Some(server) => db_mysql::create_database_on(server, port, name).await,
            None => self.state.orchestrator.postgres.create_database(name).await,
        };
        let Err(e) = result else {
            return Ok(());
        };
        let taken = match server {
            Some(_) => db_mysql::is_database_exists_error(&e),
            None => kaarrot_services::postgres::is_database_exists_error(&e),
        };
        Err(if taken {
            DbCreateError::AlreadyExists
        } else {
            DbCreateError::Other(e.to_string())
        })
    }

    async fn drop_database(&self, engine: DbEngine, name: &str) -> Result<(), String> {
        let port = self.state.orchestrator.db_port(engine);
        match my_server(engine) {
            Some(server) => db_mysql::drop_database_on(server, port, name).await,
            None => self.state.orchestrator.postgres.drop_database(name).await,
        }
        .map_err(|e| e.to_string())
    }

    async fn existing_cert(&self, domain: &str) -> Result<Option<CertPaths>, String> {
        let found = CertManager::cert_path(&self.ctx, domain).map_err(|e| e.to_string())?;
        Ok(found.map(|pair| CertPaths {
            cert_path: pair.cert_path,
            key_path: pair.key_path,
        }))
    }

    async fn issue_cert(&self, domain: &str) -> Result<CertPaths, String> {
        let pair = local_ca::ensure_cert(&self.ctx, &self.state.certs, domain)
            .await
            .map_err(|e| e.to_string())?;
        Ok(CertPaths {
            cert_path: pair.cert_path,
            key_path: pair.key_path,
        })
    }

    async fn remove_cert(&self, domain: &str) -> Result<(), String> {
        CertManager::remove(&self.ctx, domain)
            .await
            .map_err(|e| e.to_string())
    }

    async fn write_vhosts(&self, req: VhostRequest<'_>) -> Result<(), String> {
        let php_port = php::php_port(req.php_version);
        vhost_apache::write_vhost(
            &self.ctx,
            req.domain,
            req.aliases,
            req.doc_root,
            req.ssl,
            php_port,
        )
        .await
        .map_err(|e| format!("Failed to write Apache vhost: {e}"))?;

        if let Some(nginx_root) = self.state.orchestrator.nginx.install_root().await {
            if let Err(e) = vhost_nginx::write_server_block(
                &self.ctx,
                &nginx_root,
                req.domain,
                req.aliases,
                req.doc_root,
                req.ssl,
                php_port,
            )
            .await
            {
                tracing::warn!("Nginx server block for {} skipped: {e}", req.domain);
                self.ctx.emit(Event::ProjectWarning(ProjectWarning {
                    domain: req.domain.to_owned(),
                    message: e.to_string(),
                }));
            }
        }
        Ok(())
    }

    async fn remove_vhosts(&self, domain: &str) -> Result<(), String> {
        vhost_apache::remove_vhost(&self.ctx, domain)
            .await
            .map_err(|e| format!("Failed to remove Apache vhost: {e}"))?;
        let _ = vhost_nginx::remove_server_block(&self.ctx, domain).await;
        Ok(())
    }

    async fn add_hosts_entries(&self, hostnames: &[String]) -> Result<(), String> {
        self.backup_hosts().await;
        hosts::add_entries(hostnames).await.map_err(|e| format!("{e:#}"))
    }

    async fn replace_hosts_entries(&self, old: &[String], new: &[String]) -> Result<(), String> {
        self.backup_hosts().await;
        hosts::replace_entries(old, new).await.map_err(|e| format!("{e:#}"))
    }

    async fn remove_hosts_entries(&self, hostnames: &[String]) -> Result<(), String> {
        self.backup_hosts().await;
        hosts::remove_entries(hostnames).await.map_err(|e| format!("{e:#}"))
    }

    async fn restart_web_servers(&self) -> Result<(), String> {
        match self.state.orchestrator.stop("apache").await {
            Ok(_) => {}
            Err(e) => tracing::warn!("Apache stop during project write skipped: {e}"),
        }
        let started = self
            .state
            .orchestrator
            .start_service(&self.ctx, "apache")
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());

        if let Err(e) = self
            .state
            .orchestrator
            .reload_if_running(&self.ctx, "nginx")
            .await
        {
            tracing::warn!("Nginx reload skipped: {e}");
        }
        started
    }

    async fn reload_web_servers(&self) {
        let _ = self
            .state
            .orchestrator
            .reload_if_running(&self.ctx, "apache")
            .await;
        let _ = self
            .state
            .orchestrator
            .reload_if_running(&self.ctx, "nginx")
            .await;
    }

    async fn ensure_php_running(&self, version: &str) -> Result<(), String> {
        self.state
            .orchestrator
            .php
            .ensure_version_running(&self.ctx, version)
            .await
            .map_err(|e| e.to_string())
    }

    async fn stop_workers(&self, project_id: &str) -> Vec<WorkerKind> {
        self.state.workers.stop_project(project_id).await
    }

    async fn resume_workers(&self, project_id: &str, kinds: &[WorkerKind]) {
        self.state
            .workers
            .resume(&self.ctx, &self.state.db, project_id, kinds)
            .await;
    }

    async fn restart_workers(&self, project_id: &str) {
        self.state
            .workers
            .restart_project(&self.ctx, &self.state.db, project_id)
            .await;
    }

    async fn forget_worker_logs(&self, project_id: &str) {
        if !crate::workers::pure::is_safe_id(project_id) {
            return;
        }
        let Ok(dir) = kaarrot_services::logging::project_worker_log_dir(&self.ctx, project_id) else {
            return;
        };
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::debug!("could not remove {}: {e}", dir.display()),
        }
    }
}

fn my_server(engine: DbEngine) -> Option<MyServer> {
    match engine {
        DbEngine::Mysql => Some(MyServer::MySql),
        DbEngine::Mariadb => Some(MyServer::MariaDb),
        DbEngine::Postgres => None,
    }
}

impl RealSteps<'_> {
    async fn backup_hosts(&self) {
        if let Err(e) = hosts::backup(&self.ctx).await {
            tracing::warn!("Hosts backup skipped: {e}");
        }
    }
}
