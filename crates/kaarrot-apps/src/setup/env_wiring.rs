use kaarrot_services::manifest::ServiceManifest;

use super::util::{get_env_var, set_env_var};

pub struct WireContext<'a> {
    pub database: &'a str,
    pub port: u16,
    pub provisioned: bool,
}

pub fn wire_env(content: &str, manifest: &ServiceManifest, ctx: &WireContext) -> String {
    let mut out = content.to_string();
    for var in &manifest.env_vars {
        if applies(&out, var, ctx) {
            let value = resolve_placeholders(&var.value, ctx);
            out = set_env_var(&out, &var.key, &value);
        }
    }
    out
}

fn applies(content: &str, var: &kaarrot_services::manifest::EnvVar, ctx: &WireContext) -> bool {
    match (&var.when_key, &var.when_value) {
        (Some(when_key), Some(when_value)) => {
            let already = get_env_var(content, when_key).as_deref() == Some(when_value.as_str());
            let is_gating_var = var.key == *when_key;
            already || (is_gating_var && ctx.provisioned)
        }
        _ => true,
    }
}

fn resolve_placeholders(value: &str, ctx: &WireContext) -> String {
    value
        .replace("{{database}}", ctx.database)
        .replace("{{port}}", &ctx.port.to_string())
}

pub fn wire_dsn(
    content: &str,
    key: &str,
    new_dsn: &str,
    our_schemes: &[&str],
    provisioned: bool,
) -> String {
    let existing_is_ours = get_env_var(content, key)
        .map(|v| scheme_of(&v))
        .map(|s| our_schemes.iter().any(|os| os.eq_ignore_ascii_case(&s)))
        .unwrap_or(false);
    if provisioned || existing_is_ours {
        set_env_var(content, key, new_dsn)
    } else {
        content.to_string()
    }
}

fn scheme_of(dsn: &str) -> String {
    let v = dsn.trim().trim_matches('"').trim_matches('\'');
    v.split("://").next().unwrap_or("").to_string()
}

fn has_real_value(content: &str, key: &str) -> bool {
    match get_env_var(content, key) {
        Some(v) => {
            let t = v.trim().trim_matches('"').trim_matches('\'');
            !t.is_empty() && !t.eq_ignore_ascii_case("null")
        }
        None => false,
    }
}

fn wire_block(
    content: &str,
    manifest: &ServiceManifest,
    guard_keys: &[&str],
    host: &str,
) -> String {
    if guard_keys.iter().any(|k| has_real_value(content, k)) {
        return content.to_string();
    }
    let mut out = content.to_string();
    for var in &manifest.env_vars {
        let value = var
            .value
            .replace("{{host}}", host)
            .replace("{{port}}", &manifest.default_port.to_string());
        out = set_env_var(&out, &var.key, &value);
    }
    out
}

pub fn wire_mailpit_laravel(content: &str, manifest: &ServiceManifest, host: &str) -> String {
    wire_block(content, manifest, &["MAIL_USERNAME", "MAIL_PASSWORD"], host)
}

pub fn wire_redis_laravel(content: &str, manifest: &ServiceManifest, host: &str) -> String {
    wire_block(content, manifest, &["REDIS_PASSWORD"], host)
}

pub fn wire_mailpit_symfony(content: &str, host: &str, port: u16) -> String {
    let keep_existing = match get_env_var(content, "MAILER_DSN") {
        Some(v) => {
            let scheme = scheme_of(&v);
            let is_placeholder = scheme.is_empty() || scheme.eq_ignore_ascii_case("null");
            let is_local = v.contains("127.0.0.1") || v.contains("localhost");
            !is_placeholder && !is_local
        }
        None => false,
    };
    if keep_existing {
        return content.to_string();
    }
    set_env_var(content, "MAILER_DSN", &format!("smtp://{host}:{port}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_services::manifest::mysql_manifest;

    fn wire(content: &str, provisioned: bool) -> String {
        wire_env(
            content,
            &mysql_manifest(),
            &WireContext { database: "my_app", port: 3306, provisioned },
        )
    }

    #[test]
    fn provisioned_sets_mysql_even_when_template_defaults_to_sqlite() {
        let env = "APP_NAME=Laravel\nDB_CONNECTION=sqlite\n# DB_HOST=127.0.0.1\n# DB_PORT=3306\n# DB_DATABASE=laravel\n# DB_USERNAME=root\n# DB_PASSWORD=\n";
        let out = wire(env, true);
        assert_eq!(get_env_var(&out, "DB_CONNECTION").as_deref(), Some("mysql"));
        assert_eq!(get_env_var(&out, "DB_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get_env_var(&out, "DB_DATABASE").as_deref(), Some("my_app"));
        assert_eq!(get_env_var(&out, "DB_PORT").as_deref(), Some("3306"));
        assert_eq!(get_env_var(&out, "DB_USERNAME").as_deref(), Some("root"));
    }

    #[test]
    fn unprovisioned_postgres_project_is_left_untouched() {
        let env = "DB_CONNECTION=pgsql\nDB_HOST=127.0.0.1\nDB_PORT=5432\nDB_DATABASE=shop\n";
        let out = wire(env, false);
        assert_eq!(get_env_var(&out, "DB_CONNECTION").as_deref(), Some("pgsql"));
        assert_eq!(get_env_var(&out, "DB_PORT").as_deref(), Some("5432"));
        assert_eq!(get_env_var(&out, "DB_DATABASE").as_deref(), Some("shop"));
    }

    #[test]
    fn unprovisioned_sqlite_project_is_left_untouched() {
        let env = "DB_CONNECTION=sqlite\n";
        let out = wire(env, false);
        assert_eq!(get_env_var(&out, "DB_CONNECTION").as_deref(), Some("sqlite"));
        assert_eq!(get_env_var(&out, "DB_HOST"), None);
    }

    #[test]
    fn unprovisioned_mysql_project_gets_connection_details_filled() {
        let env = "DB_CONNECTION=mysql\nDB_HOST=\nDB_DATABASE=\n";
        let out = wire(env, false);
        assert_eq!(get_env_var(&out, "DB_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get_env_var(&out, "DB_DATABASE").as_deref(), Some("my_app"));
    }

    fn wire_with(manifest: &ServiceManifest, content: &str, provisioned: bool) -> String {
        wire_env(
            content,
            manifest,
            &WireContext { database: "my_app", port: manifest.default_port, provisioned },
        )
    }

    #[test]
    fn a_mariadb_project_is_pointed_at_the_managed_mariadb() {
        let maria = kaarrot_services::manifest::mariadb_manifest();
        let env = "DB_CONNECTION=mariadb\nDB_HOST=db.internal\nDB_PORT=3306\nDB_USERNAME=app\n";
        let out = wire_with(&maria, env, false);
        assert_eq!(get_env_var(&out, "DB_CONNECTION").as_deref(), Some("mariadb"));
        assert_eq!(get_env_var(&out, "DB_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get_env_var(&out, "DB_PORT").as_deref(), Some("3307"));
        assert_eq!(get_env_var(&out, "DB_USERNAME").as_deref(), Some("root"));
        assert_eq!(get_env_var(&out, "DB_DATABASE").as_deref(), Some("my_app"));
    }

    #[test]
    fn a_pgsql_project_is_pointed_at_the_managed_postgres() {
        let pg = kaarrot_services::manifest::postgres_manifest();
        let env = "DB_CONNECTION=pgsql\nDB_PORT=6543\n";
        let out = wire_with(&pg, env, false);
        assert_eq!(get_env_var(&out, "DB_CONNECTION").as_deref(), Some("pgsql"));
        assert_eq!(get_env_var(&out, "DB_PORT").as_deref(), Some("5432"));
        assert_eq!(get_env_var(&out, "DB_USERNAME").as_deref(), Some("postgres"));
        assert_eq!(get_env_var(&out, "DB_PASSWORD").as_deref(), Some(""));
    }

    #[test]
    fn mariadb_and_postgres_never_flip_an_unprovisioned_project() {
        let manifests = [
            kaarrot_services::manifest::mariadb_manifest(),
            kaarrot_services::manifest::postgres_manifest(),
        ];
        let projects = [
            "DB_CONNECTION=mysql\nDB_PORT=3306\nDB_DATABASE=shop\n",
            "DB_CONNECTION=sqlite\n",
            "DB_CONNECTION=sqlsrv\nDB_PORT=1433\n",
            "APP_NAME=NoDriverYet\n",
        ];
        for m in &manifests {
            for env in projects {
                assert_eq!(wire_with(m, env, false), env, "{} rewrote {env:?}", m.name);
            }
        }
        let maria_project = "DB_CONNECTION=mariadb\nDB_PORT=3307\n";
        assert_eq!(wire_with(&manifests[1], maria_project, false), maria_project);
        let pg_project = "DB_CONNECTION=pgsql\nDB_PORT=5432\n";
        assert_eq!(wire_with(&manifests[0], pg_project, false), pg_project);
    }

    #[test]
    fn a_provisioned_mariadb_or_postgres_database_sets_its_driver() {
        let cases = [
            (kaarrot_services::manifest::mariadb_manifest(), "mariadb", "3307", "root"),
            (kaarrot_services::manifest::postgres_manifest(), "pgsql", "5432", "postgres"),
        ];
        for (m, driver, port, user) in cases {
            for env in ["DB_CONNECTION=sqlite\n", "DB_CONNECTION=mysql\nDB_PORT=3306\n"] {
                let out = wire_with(&m, env, true);
                assert_eq!(get_env_var(&out, "DB_CONNECTION").as_deref(), Some(driver));
                assert_eq!(get_env_var(&out, "DB_PORT").as_deref(), Some(port));
                assert_eq!(get_env_var(&out, "DB_USERNAME").as_deref(), Some(user));
                assert_eq!(get_env_var(&out, "DB_DATABASE").as_deref(), Some("my_app"));
            }
        }
    }

    #[test]
    fn mysql_leaves_a_mariadb_project_alone() {
        let env = "DB_CONNECTION=mariadb\nDB_PORT=3307\n";
        assert_eq!(wire(env, false), env);
    }

    const NEW_DSN: &str = "mysql://root@127.0.0.1:3306/my_app?serverVersion=8.0.39&charset=utf8mb4";

    #[test]
    fn provisioned_overwrites_dsn_even_when_template_is_postgres() {
        let env = "DATABASE_URL=\"postgresql://app:pw@127.0.0.1:5432/app?serverVersion=16\"\n";
        let out = wire_dsn(env, "DATABASE_URL", NEW_DSN, &["mysql"], true);
        assert_eq!(get_env_var(&out, "DATABASE_URL").as_deref(), Some(NEW_DSN));
    }

    #[test]
    fn unprovisioned_postgres_dsn_is_left_untouched() {
        let env = "DATABASE_URL=\"postgresql://app:pw@127.0.0.1:5432/app?serverVersion=16\"\n";
        let out = wire_dsn(env, "DATABASE_URL", NEW_DSN, &["mysql"], false);
        assert_eq!(out, env);
    }

    #[test]
    fn unprovisioned_mysql_dsn_is_refreshed() {
        let env = "DATABASE_URL=mysql://old@127.0.0.1:3306/old\n";
        let out = wire_dsn(env, "DATABASE_URL", NEW_DSN, &["mysql"], false);
        assert_eq!(get_env_var(&out, "DATABASE_URL").as_deref(), Some(NEW_DSN));
    }

    #[test]
    fn unprovisioned_absent_dsn_is_not_invented() {
        let env = "APP_ENV=dev\n";
        let out = wire_dsn(env, "DATABASE_URL", NEW_DSN, &["mysql"], false);
        assert_eq!(out, env);
    }

    fn mailpit() -> kaarrot_services::manifest::ServiceManifest {
        kaarrot_services::manifest::mailpit_manifest()
    }

    #[test]
    fn laravel_mail_points_at_mailpit_when_no_real_creds() {
        let env = "MAIL_MAILER=log\nMAIL_HOST=127.0.0.1\nMAIL_PORT=2525\nMAIL_USERNAME=null\nMAIL_PASSWORD=null\n";
        let out = wire_mailpit_laravel(env, &mailpit(), "127.0.0.1");
        assert_eq!(get_env_var(&out, "MAIL_MAILER").as_deref(), Some("smtp"));
        assert_eq!(get_env_var(&out, "MAIL_PORT").as_deref(), Some("1025"));
        assert_eq!(get_env_var(&out, "MAIL_HOST").as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn laravel_mail_left_alone_when_real_credentials_present() {
        let env = "MAIL_MAILER=smtp\nMAIL_HOST=smtp.mailgun.org\nMAIL_PORT=587\nMAIL_USERNAME=postmaster@app\nMAIL_PASSWORD=s3cret\n";
        let out = wire_mailpit_laravel(env, &mailpit(), "127.0.0.1");
        assert_eq!(out, env);
    }

    #[test]
    fn symfony_mailer_dsn_replaces_null_placeholder() {
        let env = "MAILER_DSN=null://null\n";
        let out = wire_mailpit_symfony(env, "127.0.0.1", 1025);
        assert_eq!(get_env_var(&out, "MAILER_DSN").as_deref(), Some("smtp://127.0.0.1:1025"));
    }

    #[test]
    fn symfony_mailer_dsn_preserves_real_remote_host() {
        let env = "MAILER_DSN=smtp://user:pw@smtp.mailgun.org:587\n";
        let out = wire_mailpit_symfony(env, "127.0.0.1", 1025);
        assert_eq!(out, env);
    }

    fn redis() -> kaarrot_services::manifest::ServiceManifest {
        kaarrot_services::manifest::redis_manifest()
    }

    #[test]
    fn laravel_redis_points_at_managed_instance() {
        let env = "REDIS_HOST=127.0.0.1\nREDIS_PORT=6379\nREDIS_PASSWORD=null\n";
        let out = wire_redis_laravel(env, &redis(), "127.0.0.1");
        assert_eq!(get_env_var(&out, "REDIS_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get_env_var(&out, "REDIS_PORT").as_deref(), Some("6379"));
    }

    #[test]
    fn laravel_redis_left_alone_when_password_set() {
        let env = "REDIS_HOST=redis.upstash.io\nREDIS_PORT=6379\nREDIS_PASSWORD=s3cret\n";
        let out = wire_redis_laravel(env, &redis(), "127.0.0.1");
        assert_eq!(out, env);
    }
}
