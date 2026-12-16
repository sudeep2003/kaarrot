use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{anyhow, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use kaarrot_core::DbEngine;

const SUFFIX: &str = ".sql.gz";

#[must_use]
pub const fn archive_prefix(engine: DbEngine) -> &'static str {
    match engine {
        DbEngine::Mysql => "backup-",
        DbEngine::Mariadb => "mariadb-backup-",
        DbEngine::Postgres => "postgres-backup-",
    }
}

pub async fn run_backup(
    mysqldump: &Path,
    out_dir: &Path,
    databases: &[String],
    keep: usize,
    stamp: &str,
) -> Result<PathBuf> {
    let port = DbEngine::Mysql.default_port();
    run_backup_for(DbEngine::Mysql, port, mysqldump, out_dir, databases, keep, stamp).await
}

pub async fn run_backup_for(
    engine: DbEngine,
    port: u16,
    dump_tool: &Path,
    out_dir: &Path,
    databases: &[String],
    keep: usize,
    stamp: &str,
) -> Result<PathBuf> {
    if !is_stamp(stamp) {
        return Err(anyhow!("backup stamp must look like 20260820-143005, got {stamp:?}"));
    }
    let databases = backup_set_for(engine, databases);
    if databases.is_empty() {
        return Err(anyhow!(
            "nothing to back up: there are no databases besides {}'s own",
            engine.label()
        ));
    }
    tokio::fs::create_dir_all(out_dir).await?;

    let prefix = archive_prefix(engine);
    let archive = out_dir.join(format!("{prefix}{stamp}{SUFFIX}"));
    let partial = out_dir.join(format!("{prefix}{stamp}{SUFFIX}.partial"));
    let tool = dump_tool.to_path_buf();
    let runs = dump_runs(engine, port, &databases);
    let target = archive.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let done = dump_to(&tool, &runs, &partial).and_then(|()| {
            std::fs::rename(&partial, &target)
                .with_context(|| format!("naming the finished backup {}", target.display()))
        });
        if done.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        done
    })
    .await??;

    prune(out_dir, keep.max(1), prefix).await?;
    Ok(archive)
}

#[must_use]
pub fn backup_set(requested: &[String]) -> Vec<String> {
    backup_set_for(DbEngine::Mysql, requested)
}

#[must_use]
pub fn backup_set_for(engine: DbEngine, requested: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    requested
        .iter()
        .filter(|name| !is_system_db_for(engine, name))
        .filter(|name| seen.insert(name.to_ascii_lowercase()))
        .cloned()
        .collect()
}

fn is_system_db_for(engine: DbEngine, name: &str) -> bool {
    match engine {
        DbEngine::Mysql | DbEngine::Mariadb => crate::mysql::is_system_db(name),
        DbEngine::Postgres => {
            const SYSTEM: [&str; 3] = ["postgres", "template0", "template1"];
            SYSTEM.contains(&name.to_ascii_lowercase().as_str())
        }
    }
}

#[must_use]
pub fn dump_runs(engine: DbEngine, port: u16, databases: &[String]) -> Vec<Vec<String>> {
    let port = format!("--port={port}");
    match engine {
        DbEngine::Mysql | DbEngine::Mariadb => {
            let mut args = vec![
                "--host=127.0.0.1".to_owned(),
                port,
                "--user=root".to_owned(),
                "--single-transaction".to_owned(),
                "--routines".to_owned(),
                "--events".to_owned(),
                "--databases".to_owned(),
            ];
            args.extend(databases.iter().cloned());
            vec![args]
        }
        DbEngine::Postgres => databases
            .iter()
            .map(|db| {
                vec![
                    "--host=127.0.0.1".to_owned(),
                    port.clone(),
                    "--username=postgres".to_owned(),
                    "--no-password".to_owned(),
                    "--create".to_owned(),
                    "--clean".to_owned(),
                    "--if-exists".to_owned(),
                    format!("--dbname={}", pg_dbname_conninfo(db)),
                ]
            })
            .collect(),
    }
}

fn pg_dbname_conninfo(db: &str) -> String {
    let escaped = db.replace('\\', "\\\\").replace('\'', "\\'");
    format!("dbname='{escaped}'")
}

fn dump_to(tool: &Path, runs: &[Vec<String>], partial: &Path) -> Result<()> {
    let file = std::fs::File::create_new(partial)
        .with_context(|| format!("writing the backup to {}", partial.display()))?;
    let mut gz = GzEncoder::new(BufWriter::new(file), Compression::default());
    for args in runs {
        dump_one(tool, args, &mut gz)?;
    }
    let mut out = gz
        .finish()
        .with_context(|| format!("writing the backup to {}", partial.display()))?;
    out.flush()?;
    out.get_ref().sync_all()?;
    Ok(())
}

fn dump_one(tool: &Path, args: &[String], sink: &mut impl Write) -> Result<()> {
    let name = tool
        .file_stem()
        .map_or_else(|| "the dump tool".to_owned(), |s| s.to_string_lossy().into_owned());
    let mut child = std::process::Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("failed to run {name}: {e}"))?;

    let stderr = child.stderr.take();
    let stderr = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });

    let written = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("{name}'s output was not captured"))
        .and_then(|stdout| {
            std::io::copy(&mut BufReader::with_capacity(64 * 1024, stdout), sink)
                .map(|_| ())
                .map_err(anyhow::Error::from)
        })
        .context("writing the backup");
    if written.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| anyhow!("waiting for {name}: {e}"))?;
    let stderr = stderr.join().unwrap_or_default();
    written?;
    if !status.success() {
        return Err(anyhow!(
            "{name} failed (exit {:?}): {}",
            status.code(),
            stderr.trim()
        ));
    }
    Ok(())
}

fn is_stamp(stamp: &str) -> bool {
    let b = stamp.as_bytes();
    b.len() == 15
        && b.iter().enumerate().all(|(i, c)| if i == 8 { *c == b'-' } else { c.is_ascii_digit() })
}

fn is_archive_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
        .is_some_and(is_stamp)
}

async fn prune(dir: &Path, keep: usize, prefix: &str) -> Result<()> {
    let mut backups: Vec<PathBuf> = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(e) = entries.next_entry().await? {
        if e.file_name().to_str().is_some_and(|n| is_archive_name(n, prefix))
            && e.file_type().await?.is_file()
        {
            backups.push(e.path());
        }
    }
    backups.sort();
    for old in backups.iter().take(backups.len().saturating_sub(keep)) {
        let _ = tokio::fs::remove_file(old).await;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::time::{Duration, Instant};

    const STAMP: &str = "20260926-101500";

    fn fake_dumper(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("fake-mysqldump.cmd");
        std::fs::write(&path, format!("@echo off\r\n{body}")).unwrap();
        path
    }

    fn dbs(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    fn gunzip(path: &Path) -> String {
        let mut out = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
            .read_to_string(&mut out)
            .unwrap();
        out
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_dump_lands_in_its_archive_and_nothing_else_is_left() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let dumper = fake_dumper(tools.path(), "echo -- dump start\r\necho %*\r\necho -- dump end\r\n");

        let path = run_backup(&dumper, out.path(), &dbs(&["shop", "blog"]), 5, STAMP)
            .await
            .unwrap();

        assert_eq!(path, out.path().join(format!("backup-{STAMP}.sql.gz")));
        let sql = gunzip(&path);
        assert!(sql.contains("-- dump start") && sql.contains("-- dump end"), "{sql}");
        assert!(sql.contains("--databases shop blog") && sql.contains("--single-transaction"), "{sql}");
        assert!(!sql.contains("--all-databases"), "{sql}");
        assert_eq!(names(out.path()), vec![format!("backup-{STAMP}.sql.gz")]);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_servers_own_schemas_are_never_in_the_dump() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let dumper = fake_dumper(tools.path(), "echo args: %*\r\n");

        let requested = dbs(&["mysql", "shop", "SYS", "information_schema", "performance_schema", "blog"]);
        let path = run_backup(&dumper, out.path(), &requested, 5, STAMP).await.unwrap();

        let sql = gunzip(&path);
        assert!(sql.contains("--databases shop blog"), "{sql}");
        for system in ["mysql", "sys", "information_schema", "performance_schema"] {
            assert!(!sql.contains(&format!(" {system}")), "{system} leaked into: {sql}");
        }
    }

    #[tokio::test]
    async fn only_system_schemas_is_an_error_and_writes_nothing() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let dumper = fake_dumper(tools.path(), "echo should not run\r\n");

        let err = run_backup(&dumper, out.path(), &dbs(&["mysql", "sys"]), 5, STAMP)
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("nothing to back up"), "{err}");
        assert!(names(out.path()).is_empty(), "{:?}", names(out.path()));
    }

    #[test]
    fn backup_set_drops_system_schemas_and_duplicates_keeping_order() {
        let set = backup_set(&dbs(&["shop", "mysql", "Shop", "blog", "sys", "blog"]));
        assert_eq!(set, vec!["shop".to_string(), "blog".to_string()]);
        assert!(backup_set(&dbs(&["information_schema", "performance_schema"])).is_empty());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_failed_dump_leaves_no_archive() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let dumper = fake_dumper(
            tools.path(),
            "echo -- half a dump\r\necho Got error: 2013: Lost connection 1>&2\r\nexit /b 2\r\n",
        );

        let err = run_backup(&dumper, out.path(), &dbs(&["shop"]), 5, STAMP)
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("Lost connection") && err.contains("exit Some(2)"), "{err}");
        assert!(names(out.path()).is_empty(), "{:?}", names(out.path()));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_dump_reaches_disk_while_the_dumper_is_still_running() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let go = tools.path().join("go");
        let dumper = fake_dumper(
            tools.path(),
            &format!(
                "setlocal enabledelayedexpansion\r\n\
                 for /L %%i in (1,1,6000) do echo INSERT INTO t VALUES (%%i,!RANDOM!!RANDOM!,!RANDOM!);\r\n\
                 :wait\r\n\
                 if not exist \"{}\" (ping -n 2 127.0.0.1 >nul & goto wait)\r\n\
                 echo -- dump end\r\n",
                go.display()
            ),
        );
        let partial = out.path().join(format!("backup-{STAMP}.sql.gz.partial"));
        let archive = out.path().join(format!("backup-{STAMP}.sql.gz"));

        let task = {
            let (dumper, dir) = (dumper.clone(), out.path().to_path_buf());
            tokio::spawn(async move { run_backup(&dumper, &dir, &dbs(&["shop"]), 5, STAMP).await })
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0) == 0 {
            assert!(Instant::now() < deadline, "nothing reached disk while the dump ran: {:?}", names(out.path()));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!archive.exists(), "an unfinished dump already has the archive name");

        std::fs::write(&go, "").unwrap();
        let path = task.await.unwrap().unwrap();
        assert_eq!(path, archive);
        let sql = gunzip(&archive);
        assert!(sql.contains("VALUES (6000,") && sql.trim_end().ends_with("-- dump end"), "{}", sql.len());
        assert_eq!(names(out.path()), vec![format!("backup-{STAMP}.sql.gz")]);
    }

    #[test]
    fn each_engine_dumps_with_its_own_tool_shape() {
        let maria = dump_runs(DbEngine::Mariadb, 3307, &dbs(&["shop", "blog"]));
        assert_eq!(maria.len(), 1);
        assert!(maria[0].contains(&"--port=3307".to_string()), "{maria:?}");
        assert!(maria[0].ends_with(&["--databases".into(), "shop".into(), "blog".into()]));

        let pg = dump_runs(DbEngine::Postgres, 5432, &dbs(&["shop", "a=b"]));
        assert_eq!(pg.len(), 2, "one pg_dump per database");
        for run in &pg {
            for flag in ["--port=5432", "--username=postgres", "--no-password", "--create", "--clean"] {
                assert!(run.contains(&flag.to_string()), "{flag} missing: {run:?}");
            }
        }
        assert_eq!(pg[1].last().unwrap(), "--dbname=dbname='a=b'");
    }

    #[test]
    fn the_dump_targets_the_port_it_is_given() {
        for engine in [DbEngine::Mariadb, DbEngine::Postgres] {
            for run in dump_runs(engine, 5433, &dbs(&["shop"])) {
                assert!(run.contains(&"--port=5433".to_string()), "{engine:?}: {run:?}");
                let default = format!("--port={}", engine.default_port());
                assert!(!run.contains(&default), "{engine:?}: {run:?}");
            }
        }
    }

    #[test]
    fn each_engine_keeps_its_own_system_databases_out() {
        let pg = backup_set_for(DbEngine::Postgres, &dbs(&["postgres", "shop", "TEMPLATE1", "mysql"]));
        assert_eq!(pg, dbs(&["shop", "mysql"]));
        let maria = backup_set_for(DbEngine::Mariadb, &dbs(&["mysql", "sys", "shop"]));
        assert_eq!(maria, dbs(&["shop"]));
    }

    #[tokio::test]
    async fn pruning_one_engine_leaves_the_others_archives_alone() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "backup-20260101-000000.sql.gz",
            "mariadb-backup-20260101-000000.sql.gz",
            "mariadb-backup-20260102-000000.sql.gz",
            "postgres-backup-20260101-000000.sql.gz",
        ] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        prune(dir.path(), 1, archive_prefix(DbEngine::Mariadb)).await.unwrap();
        assert_eq!(
            names(dir.path()),
            vec![
                "backup-20260101-000000.sql.gz",
                "mariadb-backup-20260102-000000.sql.gz",
                "postgres-backup-20260101-000000.sql.gz",
            ]
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_postgres_backup_concatenates_one_dump_per_database() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let dumper = fake_dumper(tools.path(), "echo -- part %8\r\n");

        let path = run_backup_for(
            DbEngine::Postgres,
            5432,
            &dumper,
            out.path(),
            &dbs(&["template0", "shop", "blog"]),
            5,
            STAMP,
        )
        .await
        .unwrap();

        assert_eq!(path, out.path().join(format!("postgres-backup-{STAMP}.sql.gz")));
        let sql = gunzip(&path);
        let shop = sql.find("dbname='shop'").unwrap();
        let blog = sql.find("dbname='blog'").unwrap();
        assert!(shop < blog, "{sql}");
        assert!(!sql.contains("template0"), "{sql}");
    }

    #[tokio::test]
    async fn pruning_removes_only_its_own_older_archives() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "backup-20260101-000000.sql.gz",
            "backup-20260102-000000.sql.gz",
            "backup-2019-photos.tar.gz",
            "backup-notes.gz",
            "backup-20260103-000000.sql.gz.partial",
            "old-backup-20250101-000000.sql.gz",
        ] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }

        prune(dir.path(), 1, "backup-").await.unwrap();

        assert_eq!(
            names(dir.path()),
            vec![
                "backup-2019-photos.tar.gz",
                "backup-20260102-000000.sql.gz",
                "backup-20260103-000000.sql.gz.partial",
                "backup-notes.gz",
                "old-backup-20250101-000000.sql.gz",
            ]
        );
    }
}
