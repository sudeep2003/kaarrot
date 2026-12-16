use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use sqlx::{Row, SqlitePool};

use kaarrot_core::{CommandOutput, ToolPlan};
use kaarrot_platform::ctx::Ctx;
use kaarrot_platform::launch::{prefixed_path, resolve_on_path};

use crate::php_env::{self, PhpSelection};

const ALLOWED: &[&str] = &[
    "composer", "php", "node", "npm", "npx", "yarn", "pnpm", "bun", "git",
];

pub fn is_allowed(program: &str) -> bool {
    ALLOWED.contains(&program)
}

async fn project_root(db: &SqlitePool, project_id: &str) -> Result<PathBuf> {
    let row = sqlx::query("SELECT root_path FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| anyhow!("project not found: {project_id}"))?;
    Ok(PathBuf::from(row.get::<String, _>("root_path")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub path_prefix: Vec<PathBuf>,
    pub env: Vec<(&'static str, OsString)>,
    pub search_path: bool,
}

impl Spec {
    fn on_path(program: &str, args: &[String]) -> Self {
        Self {
            program: OsString::from(program),
            args: args.iter().map(OsString::from).collect(),
            path_prefix: Vec::new(),
            env: Vec::new(),
            search_path: true,
        }
    }
}

pub async fn run(
    ctx: &Ctx,
    db: &SqlitePool,
    project_id: &str,
    program: &str,
    args: &[String],
) -> Result<CommandOutput> {
    let (spec, dir) = resolve(ctx, db, project_id, program, args).await?;
    spawn_capture(&spec, &dir).await
}

pub async fn plan(
    ctx: &Ctx,
    db: &SqlitePool,
    project_id: &str,
    program: &str,
    args: &[String],
) -> Result<ToolPlan> {
    let (spec, dir) = resolve(ctx, db, project_id, program, args).await?;
    Ok(ToolPlan {
        program: spec.program.to_string_lossy().into_owned(),
        args: spec.args.iter().map(|a| a.to_string_lossy().into_owned()).collect(),
        cwd: dir.display().to_string(),
        env: spec
            .env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.to_string_lossy().into_owned()))
            .collect(),
        path_prefix: spec.path_prefix.iter().map(|p| p.display().to_string()).collect(),
        search_path: spec.search_path,
    })
}

async fn resolve(
    ctx: &Ctx,
    db: &SqlitePool,
    project_id: &str,
    program: &str,
    args: &[String],
) -> Result<(Spec, PathBuf)> {
    if !is_allowed(program) {
        return Err(anyhow!(
            "`{program}` is not an allowed tool (allowed: {})",
            ALLOWED.join(", ")
        ));
    }
    let dir = project_root(db, project_id).await?;

    let spec = if php_env::is_php_tool(program) {
        let selection = php_env::select_for_project(db, project_id).await?;
        tracing::debug!(
            program,
            version = %selection.version,
            php = %selection.php_bin.display(),
            source = ?selection.source,
            "running a PHP tool under the site's pinned PHP"
        );
        php_spec(ctx, &selection, program, args).await
    } else if is_node_tool(program) {
        let mut spec = Spec::on_path(program, args);
        if program == "bun" {
            spec.path_prefix
                .extend(crate::node::bun_bin_dir(db).await.ok().flatten());
        }
        spec.path_prefix
            .extend(crate::node::bin_dir_for_project(db, project_id).await?);
        spec
    } else {
        Spec::on_path(program, args)
    };

    Ok((spec, dir))
}

fn is_node_tool(program: &str) -> bool {
    matches!(program, "node" | "npm" | "npx" | "yarn" | "pnpm" | "bun")
}

async fn php_spec(ctx: &Ctx, selection: &PhpSelection, program: &str, args: &[String]) -> Spec {
    let mut env: Vec<(&'static str, OsString)> = Vec::new();
    if let Some(phprc) = php_env::cli_phprc(ctx, &selection.install_root).await {
        env.push(("PHPRC", phprc.into_os_string()));
    }
    if let Ok(conf_d) = kaarrot_vhost::php::conf_d_dir(ctx) {
        env.push((
            "PHP_INI_SCAN_DIR",
            OsString::from(php_env::ini_scan_dir_value(&conf_d)),
        ));
    }

    let path_prefix: Vec<PathBuf> = selection
        .php_bin
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect();

    let phar = if program == "composer" {
        php_env::composer_phar(ctx).ok().filter(|p| p.is_file())
    } else {
        None
    };

    match (program, phar) {
        ("composer", Some(phar)) => Spec {
            program: OsString::from(&selection.php_bin),
            args: std::iter::once(OsString::from(phar))
                .chain(args.iter().map(OsString::from))
                .collect(),
            path_prefix,
            env,
            search_path: false,
        },
        ("composer", None) => {
            tracing::debug!(
                "no managed composer.phar — falling back to the PATH launcher \
                 with the pinned PHP first on PATH"
            );
            Spec {
                program: OsString::from("composer"),
                args: args.iter().map(OsString::from).collect(),
                path_prefix,
                env,
                search_path: true,
            }
        }
        _ => Spec {
            program: OsString::from(&selection.php_bin),
            args: args.iter().map(OsString::from).collect(),
            path_prefix,
            env,
            search_path: false,
        },
    }
}

async fn spawn_capture(spec: &Spec, dir: &Path) -> Result<CommandOutput> {
    let child_path = prefixed_path(&spec.path_prefix, std::env::var_os("PATH"));

    let program: OsString = if spec.search_path && cfg!(windows) {
        let search = child_path.clone().or_else(|| std::env::var_os("PATH"));
        resolve_on_path(&spec.program, search.as_deref(), std::env::var_os("PATHEXT").as_deref())
            .ok_or_else(|| {
                anyhow!(
                    "`{}` was not found on PATH — install it, or check that its folder is on PATH",
                    spec.program.to_string_lossy()
                )
            })?
            .into_os_string()
    } else {
        spec.program.clone()
    };

    let mut command = tokio::process::Command::new(&program);
    command.args(&spec.args);
    if let Some(path) = child_path {
        command.env("PATH", path);
    }
    for (key, value) in &spec.env {
        command.env(key, value);
    }

    let output = command
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| anyhow!("failed to run `{}`: {e}", spec.program.to_string_lossy()))?;

    Ok(CommandOutput {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

pub async fn run_in_dir(
    program: &str,
    args: &[String],
    dir: &Path,
    extra_path: Option<&Path>,
) -> Result<CommandOutput> {
    let mut spec = Spec::on_path(program, args);
    spec.path_prefix.extend(extra_path.map(Path::to_path_buf));
    spawn_capture(&spec, dir).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    async fn db_with_project(id: &str, root: &Path) -> SqlitePool {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query("CREATE TABLE projects (id TEXT PRIMARY KEY, root_path TEXT NOT NULL)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO projects (id, root_path) VALUES (?, ?)")
            .bind(id)
            .bind(root.display().to_string())
            .execute(&db)
            .await
            .unwrap();
        db
    }

    #[tokio::test]
    async fn a_plan_describes_the_run_without_starting_it() {
        let tmp = tempfile::tempdir().unwrap();
        let site = tmp.path().join("shop");
        std::fs::create_dir_all(&site).unwrap();
        let db = db_with_project("p1", &site).await;
        let ctx = ctx_at(tmp.path());

        let plan = plan(&ctx, &db, "p1", "git", &["status".to_owned()]).await.unwrap();
        assert_eq!(plan.program, "git");
        assert_eq!(plan.args, vec!["status".to_owned()]);
        assert_eq!(plan.cwd, site.display().to_string());
        assert!(plan.search_path);

        let err = plan_err(&ctx, &db, "p1", "rm").await;
        assert!(err.contains("not an allowed tool"), "{err}");
        let err = plan_err(&ctx, &db, "missing", "git").await;
        assert!(!err.is_empty());
    }

    async fn plan_err(ctx: &Ctx, db: &SqlitePool, id: &str, program: &str) -> String {
        plan(ctx, db, id, program, &[]).await.unwrap_err().to_string()
    }

    fn ctx_at(dir: &Path) -> Ctx {
        Ctx::with_dirs(
            dir.to_path_buf(),
            None,
            std::sync::Arc::new(kaarrot_platform::ctx::NullSink),
        )
    }

    fn fake_php(data: &Path, minor: &str, patch: &str) -> (PathBuf, PathBuf) {
        let root = data.join("binaries").join(format!("php-{minor}"));
        let versioned = root.join(patch);
        std::fs::create_dir_all(versioned.join("ext")).unwrap();
        let exe = versioned.join(php_env::php_exe_name());
        std::fs::write(&exe, b"x").unwrap();
        std::fs::write(versioned.join("php.ini"), b"; test\n").unwrap();
        (root, exe)
    }

    fn selection(root: PathBuf, php_bin: PathBuf, version: &str) -> PhpSelection {
        PhpSelection {
            version: version.to_owned(),
            install_root: root,
            php_bin,
            source: php_env::PhpSource::Site,
        }
    }

    #[tokio::test]
    async fn run_in_dir_captures_output() {
        let tmp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let (program, extra) = {
            let bin = tmp.path().join("bin");
            write_echo_tool(&bin, "kaarrotfixture", "REAL");
            ("kaarrotfixture", Some(bin))
        };
        #[cfg(not(windows))]
        let (program, extra) = ("echo", None::<PathBuf>);

        let out = run_in_dir(program, &["kaarrot-tooling-test".into()], tmp.path(), extra.as_deref())
            .await
            .expect("the tool should run");
        assert_eq!(out.code, 0);
        assert!(out.stdout.contains("kaarrot-tooling-test"), "stdout: {:?}", out.stdout);
    }

    #[test]
    fn allowlist_blocks_unknown_tools() {
        assert!(is_allowed("composer"));
        assert!(is_allowed("git"));
        assert!(!is_allowed("rm"));
        assert!(!is_allowed("powershell"));
    }

    #[tokio::test]
    async fn php_runs_the_pinned_interpreter_not_path() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(tmp.path());
        let (root, exe) = fake_php(tmp.path(), "8.3", "8.3.33");
        let sel = selection(root, exe.clone(), "8.3");

        let spec = php_spec(&ctx, &sel, "php", &["-v".to_owned()]).await;

        assert_eq!(spec.program, OsString::from(&exe));
        assert!(!spec.search_path, "an absolute interpreter must not be looked up on PATH");
        assert_eq!(spec.args, vec![OsString::from("-v")]);
    }

    #[tokio::test]
    async fn php_gets_phprc_from_its_own_version() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(tmp.path());
        let (root, exe) = fake_php(tmp.path(), "8.3", "8.3.33");
        let expected = root.join("8.3.33").join("php.ini");
        let sel = selection(root, exe, "8.3");

        let spec = php_spec(&ctx, &sel, "php", &[]).await;

        let phprc = spec
            .env
            .iter()
            .find(|(k, _)| *k == "PHPRC")
            .map(|(_, v)| v.clone())
            .expect("PHPRC must be set");
        assert_eq!(phprc, OsString::from(&expected));
    }

    #[tokio::test]
    async fn phprc_differs_between_two_pinned_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(tmp.path());
        let (root83, exe83) = fake_php(tmp.path(), "8.3", "8.3.33");
        let (root84, exe84) = fake_php(tmp.path(), "8.4", "8.4.24");

        let a = php_spec(&ctx, &selection(root83, exe83, "8.3"), "php", &[]).await;
        let b = php_spec(&ctx, &selection(root84, exe84, "8.4"), "php", &[]).await;

        assert_ne!(a.program, b.program);
        assert_ne!(a.env, b.env);
    }

    #[tokio::test]
    async fn php_dir_leads_path() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(tmp.path());
        let (root, exe) = fake_php(tmp.path(), "8.3", "8.3.33");
        let dir = exe.parent().unwrap().to_path_buf();

        let spec = php_spec(&ctx, &selection(root, exe, "8.3"), "php", &[]).await;

        assert_eq!(spec.path_prefix, vec![dir.clone()]);
        let path = prefixed_path(&spec.path_prefix, Some(OsString::from("C:/win"))).unwrap();
        assert!(
            path.to_string_lossy().starts_with(&dir.display().to_string()),
            "got: {path:?}"
        );
    }

    #[tokio::test]
    async fn composer_runs_the_managed_phar_under_the_pinned_php() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(tmp.path());
        let (root, exe) = fake_php(tmp.path(), "8.3", "8.3.33");
        let phar = tmp.path().join("composer").join("composer.phar");
        std::fs::create_dir_all(phar.parent().unwrap()).unwrap();
        std::fs::write(&phar, b"x").unwrap();

        let spec = php_spec(
            &ctx,
            &selection(root, exe.clone(), "8.3"),
            "composer",
            &["install".to_owned()],
        )
        .await;

        assert_eq!(spec.program, OsString::from(&exe));
        assert_eq!(
            spec.args,
            vec![OsString::from(&phar), OsString::from("install")]
        );
        assert!(!spec.search_path);
    }

    #[tokio::test]
    async fn composer_without_a_phar_falls_back_but_keeps_the_pinned_php_on_path() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ctx_at(tmp.path());
        let (root, exe) = fake_php(tmp.path(), "8.3", "8.3.33");
        let dir = exe.parent().unwrap().to_path_buf();

        let spec = php_spec(&ctx, &selection(root, exe, "8.3"), "composer", &[]).await;

        assert_eq!(spec.program, OsString::from("composer"));
        assert_eq!(spec.path_prefix, vec![dir]);
        assert!(
            spec.env.iter().any(|(k, _)| *k == "PHPRC"),
            "the fallback must still carry PHPRC"
        );
    }

    #[test]
    fn non_php_tools_stay_on_path() {
        let spec = Spec::on_path("git", &["status".to_owned()]);
        assert_eq!(spec.program, OsString::from("git"));
        assert!(spec.env.is_empty());
        assert!(spec.path_prefix.is_empty());
        assert!(spec.search_path);
    }

    #[cfg(windows)]
    fn write_echo_tool(dir: &Path, name: &str, banner: &str) {
        std::fs::create_dir_all(dir).unwrap();
        let script = format!(
            "@echo off\r\necho {banner}\r\necho ARGS %*\r\n"
        );
        std::fs::write(dir.join(format!("{name}.cmd")), script).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn an_argument_cannot_start_a_second_command() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        write_echo_tool(&bin, "kaarrotfixture", "REAL");
        let site = tmp.path().join("site");
        std::fs::create_dir_all(&site).unwrap();

        let mut spec = Spec::on_path("kaarrotfixture", &["--version&echo.KAARROT_INJECTED".to_owned()]);
        spec.path_prefix.push(bin);
        let out = spawn_capture(&spec, &site).await.unwrap();

        assert!(
            !out.stdout.lines().any(|l| l.trim() == "KAARROT_INJECTED"),
            "the shell ran a command smuggled in an argument: {:?}",
            out.stdout
        );
        assert!(
            out.stdout.contains("--version&echo.KAARROT_INJECTED"),
            "the argument did not arrive intact: {:?}",
            out.stdout
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_caret_in_an_argument_is_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        write_echo_tool(&bin, "kaarrotfixture", "REAL");
        let mut spec = Spec::on_path("kaarrotfixture", &["lodash@^4.17.0".to_owned()]);
        spec.path_prefix.push(bin);
        let out = spawn_capture(&spec, tmp.path()).await.unwrap();
        assert!(out.stdout.contains("lodash@^4.17.0"), "got {:?}", out.stdout);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_tool_is_never_resolved_from_the_site_directory() {
        std::env::remove_var("NoDefaultCurrentDirectoryInExePath");

        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        write_echo_tool(&bin, "kaarrotfixture", "REAL");
        let site = tmp.path().join("site");
        write_echo_tool(&site, "kaarrotfixture", "PLANTED");

        let mut spec = Spec::on_path("kaarrotfixture", &[]);
        spec.path_prefix.push(bin);
        let out = spawn_capture(&spec, &site).await.unwrap();

        assert!(out.stdout.contains("REAL"), "got {:?}", out.stdout);
        assert!(!out.stdout.contains("PLANTED"), "the site's own copy ran: {:?}", out.stdout);
    }
}
