use anyhow::{anyhow, Result};

use kaarrot_ipc::event::ProjectWarning;
use kaarrot_ipc::Event;
use kaarrot_core::DbEngine;
use kaarrot_services::manifest::{database_manifest, mailpit_manifest, redis_manifest};

use super::context::{SetupContext, SetupResult};
use super::env_wiring::{wire_env, wire_mailpit_laravel, wire_redis_laravel, WireContext};
use super::util::{copy_if_missing, resolve_db_name, set_env_var, write_restricted};
use crate::installer::AppInstallProgress;

pub async fn setup(ctx: &SetupContext<'_>) -> Result<SetupResult> {
    let example = ctx.project_root.join(".env.example");
    let env_path = ctx.project_root.join(".env");
    if !env_path.exists() {
        copy_if_missing(&example, &env_path).await?;
    }
    if !env_path.exists() {
        return Err(anyhow!(".env.example not found — cannot configure Laravel"));
    }

    let db_name = resolve_db_name(ctx.created_database, ctx.project_slug);
    let scheme = if ctx.ssl_enabled { "https" } else { "http" };
    let mut content = tokio::fs::read_to_string(&env_path).await?;

    let provisioned = ctx.created_database.map(|_| ctx.database_engine);
    let installed = DbInstalled {
        mariadb: ctx.orchestrator.mariadb.is_installed().await,
        postgres: ctx.orchestrator.postgres.is_installed().await,
    };
    let ports = DbPorts::from_fn(|engine| ctx.orchestrator.db_port(engine));
    content = wire_database(&content, &db_name, provisioned, installed, ports);

    if ctx.orchestrator.mailpit.is_installed().await {
        content = wire_mailpit_laravel(&content, &mailpit_manifest(), "127.0.0.1");
    }

    if ctx.orchestrator.redis.is_installed().await {
        content = wire_redis_laravel(&content, &redis_manifest(), "127.0.0.1");
    }

    content = set_env_var(&content, "APP_URL", &format!("{scheme}://{}", ctx.domain));
    write_restricted(&env_path, &content).await?;

    let url = format!("{scheme}://{}", ctx.domain);
    if ctx.created_database.is_none() {
        return Ok(SetupResult {
            message: Some(format!("Laravel is ready at {url}")),
            ..Default::default()
        });
    }

    ctx.engine.emit(Event::AppInstall(AppInstallProgress {
        app_type: "laravel".into(),
        message: "Creating the database tables…".into(),
        progress_pct: 95,
    }));
    match crate::installer::run_artisan(
        ctx.db,
        ctx.php_version,
        ctx.project_root,
        &["migrate", "--force", "--no-interaction"],
    )
    .await
    {
        Ok(_) => Ok(SetupResult {
            message: Some(format!("Laravel is ready at {url}")),
            ..Default::default()
        }),
        Err(e) => {
            tracing::warn!("migrations failed for {}: {e:#}", ctx.domain);
            let message = format!(
                "Laravel is installed at {url}, but its database tables could not be created \
                 ({e}). Run `php artisan migrate` in the project, then reload the site."
            );
            ctx.engine.emit(Event::ProjectWarning(ProjectWarning {
                domain: ctx.domain.to_string(),
                message: message.clone(),
            }));
            Ok(SetupResult {
                message: Some(message),
                ..Default::default()
            })
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DbInstalled {
    mariadb: bool,
    postgres: bool,
}

#[derive(Clone, Copy)]
struct DbPorts {
    mysql: u16,
    mariadb: u16,
    postgres: u16,
}

impl DbPorts {
    fn from_fn(port: impl Fn(DbEngine) -> u16) -> Self {
        Self {
            mysql: port(DbEngine::Mysql),
            mariadb: port(DbEngine::Mariadb),
            postgres: port(DbEngine::Postgres),
        }
    }

    const fn of(self, engine: DbEngine) -> u16 {
        match engine {
            DbEngine::Mysql => self.mysql,
            DbEngine::Mariadb => self.mariadb,
            DbEngine::Postgres => self.postgres,
        }
    }
}

fn wire_database(
    content: &str,
    db_name: &str,
    provisioned: Option<DbEngine>,
    installed: DbInstalled,
    ports: DbPorts,
) -> String {
    let wire = |content: &str, engine: DbEngine, provisioned: bool| {
        wire_env(
            content,
            &database_manifest(engine),
            &WireContext { database: db_name, port: ports.of(engine), provisioned },
        )
    };
    if let Some(engine) = provisioned {
        return wire(content, engine, true);
    }
    let mut out = wire(content, DbEngine::Mysql, false);
    for (present, engine) in [
        (installed.mariadb, DbEngine::Mariadb),
        (installed.postgres, DbEngine::Postgres),
    ] {
        if present {
            out = wire(&out, engine, false);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_db::mysql::validate_db_name;
    use kaarrot_services::manifest::mysql_manifest;

    const ENV_EXAMPLE: &str = "APP_NAME=Laravel\nDB_CONNECTION=sqlite\nDB_DATABASE=laravel\n";

    #[test]
    fn digit_leading_slug_yields_a_valid_env_database() {
        let db_name = resolve_db_name(None, "3d-shop");
        assert!(validate_db_name(&db_name).is_ok(), "{db_name} is not a creatable database name");

        let mysql = mysql_manifest();
        let out = wire_env(
            ENV_EXAMPLE,
            &mysql,
            &WireContext { database: &db_name, port: mysql.default_port, provisioned: true },
        );
        assert!(out.contains(&format!("DB_DATABASE={db_name}")), "{out}");
        assert!(!out.contains("DB_DATABASE=3d_shop"), "{out}");
    }

    use super::super::util::get_env_var;

    const LARAVEL_11: &str = "APP_NAME=Laravel
DB_CONNECTION=sqlite
# DB_HOST=127.0.0.1
# DB_PORT=3306
# DB_DATABASE=laravel
# DB_USERNAME=root
# DB_PASSWORD=
";
    const ALL: DbInstalled = DbInstalled { mariadb: true, postgres: true };
    const DEFAULT_PORTS: DbPorts = DbPorts { mysql: 3306, mariadb: 3307, postgres: 5432 };

    fn db_vars(env: &str) -> [Option<String>; 4] {
        ["DB_CONNECTION", "DB_PORT", "DB_DATABASE", "DB_USERNAME"].map(|k| get_env_var(env, k))
    }

    fn some(values: [&str; 4]) -> [Option<String>; 4] {
        values.map(|v| Some(v.to_owned()))
    }

    #[test]
    fn a_provisioned_database_sets_its_own_servers_driver() {
        let cases = [
            (DbEngine::Mysql, ["mysql", "3306", "ab_shop", "root"]),
            (DbEngine::Mariadb, ["mariadb", "3307", "ab_shop", "root"]),
            (DbEngine::Postgres, ["pgsql", "5432", "ab_shop", "postgres"]),
        ];
        let starts = [
            LARAVEL_11,
            "DB_CONNECTION=mysql
DB_PORT=3306
",
            "DB_CONNECTION=mariadb
DB_PORT=3306
",
            "DB_CONNECTION=pgsql
DB_PORT=5432
DB_USERNAME=app
",
        ];
        for (engine, expected) in cases {
            for env in starts {
                for installed in [ALL, DbInstalled::default()] {
                    let out = wire_database(env, "ab_shop", Some(engine), installed, DEFAULT_PORTS);
                    assert_eq!(db_vars(&out), some(expected), "{engine:?} from {env:?}");
                    assert_eq!(get_env_var(&out, "DB_HOST").as_deref(), Some("127.0.0.1"));
                    assert_eq!(get_env_var(&out, "DB_PASSWORD").as_deref(), Some(""));
                }
            }
        }
    }

    #[test]
    fn an_unprovisioned_project_keeps_its_driver() {
        for env in [
            LARAVEL_11,
            "DB_CONNECTION=sqlsrv
DB_PORT=1433
",
            "APP_NAME=NoDriverYet
",
        ] {
            for installed in [ALL, DbInstalled::default()] {
                assert_eq!(wire_database(env, "shop", None, installed, DEFAULT_PORTS), env, "{env:?}");
            }
        }
    }

    #[test]
    fn an_unprovisioned_project_follows_its_own_driver() {
        let mysql = wire_database("DB_CONNECTION=mysql
", "shop", None, DbInstalled::default(), DEFAULT_PORTS);
        assert_eq!(db_vars(&mysql), some(["mysql", "3306", "shop", "root"]));

        let maria = "DB_CONNECTION=mariadb
DB_PORT=3306
";
        let out = wire_database(maria, "shop", None, ALL, DEFAULT_PORTS);
        assert_eq!(db_vars(&out), some(["mariadb", "3307", "shop", "root"]));
        assert_eq!(wire_database(maria, "shop", None, DbInstalled::default(), DEFAULT_PORTS), maria);

        let pg = "DB_CONNECTION=pgsql
DB_PORT=6543
";
        let out = wire_database(pg, "shop", None, ALL, DEFAULT_PORTS);
        assert_eq!(db_vars(&out), some(["pgsql", "5432", "shop", "postgres"]));
        assert_eq!(wire_database(pg, "shop", None, DbInstalled::default(), DEFAULT_PORTS), pg);
    }

    #[test]
    fn each_server_is_wired_on_the_port_it_listens_on() {
        let moved = DbPorts { mysql: 3306, mariadb: 3308, postgres: 5433 };
        let pg = wire_database(LARAVEL_11, "shop", Some(DbEngine::Postgres), ALL, moved);
        assert_eq!(db_vars(&pg), some(["pgsql", "5433", "shop", "postgres"]));
        let maria = wire_database(LARAVEL_11, "shop", Some(DbEngine::Mariadb), ALL, moved);
        assert_eq!(db_vars(&maria), some(["mariadb", "3308", "shop", "root"]));
        let mysql = wire_database(LARAVEL_11, "shop", Some(DbEngine::Mysql), ALL, moved);
        assert_eq!(db_vars(&mysql), some(["mysql", "3306", "shop", "root"]));

        let pg_project = "DB_CONNECTION=pgsql\nDB_PORT=5432\n";
        let follows = wire_database(pg_project, "shop", None, ALL, moved);
        assert_eq!(db_vars(&follows), some(["pgsql", "5433", "shop", "postgres"]));
    }

    #[test]
    fn a_provisioned_database_name_is_used_verbatim() {
        assert_eq!(resolve_db_name(Some("db_3d_shop"), "3d-shop"), "db_3d_shop");
    }
}
