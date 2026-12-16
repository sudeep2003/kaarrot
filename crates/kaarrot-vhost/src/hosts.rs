use std::future::Future;
use std::path::PathBuf;

use anyhow::{Context, Result};

use kaarrot_platform::ctx::Ctx;

use crate::elevate;
use crate::pure::hosts_file;

const EDIT_ATTEMPTS: usize = 2;

pub fn hosts_path() -> PathBuf {
    if cfg!(target_os = "windows") {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        PathBuf::from(root).join(r"System32\drivers\etc\hosts")
    } else {
        PathBuf::from("/etc/hosts")
    }
}

pub async fn backup(ctx: &Ctx) -> Result<PathBuf> {
    let src = hosts_path();
    let content = tokio::fs::read_to_string(&src)
        .await
        .with_context(|| format!("reading {}", src.display()))?;
    let dir = ctx.app_data_dir()?.join("backups").join("hosts");
    tokio::fs::create_dir_all(&dir).await?;
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%S");
    let dest = dir.join(format!("hosts-{timestamp}.txt"));
    tokio::fs::write(&dest, content).await?;
    tracing::info!("Backed up hosts file to {}", dest.display());
    Ok(dest)
}

async fn read_hosts() -> Result<String> {
    let src = hosts_path();
    tokio::fs::read_to_string(&src)
        .await
        .with_context(|| format!("reading {}", src.display()))
}

#[must_use]
pub fn resolvable(hostnames: &[String]) -> Vec<String> {
    hosts_file::resolvable(hostnames)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[must_use]
pub fn unresolvable(hostnames: &[String]) -> Vec<String> {
    hostnames
        .iter()
        .filter(|h| hosts_file::is_wildcard(h))
        .cloned()
        .collect()
}

pub async fn add_entries(hostnames: &[String]) -> Result<()> {
    edit(|current| hosts_file::with_entries(current, hostnames)).await
}

pub async fn remove_entries(hostnames: &[String]) -> Result<()> {
    edit(|current| hosts_file::without_entries(current, hostnames)).await
}

pub async fn replace_entries(old: &[String], new: &[String]) -> Result<()> {
    edit(|current| hosts_file::replace_entries(current, old, new)).await
}

pub async fn remove_all_managed() -> Result<usize> {
    remove_all_managed_with(read_hosts, |read, next| async move {
        elevate::write_hosts(&read, &next).await
    })
    .await
}

async fn remove_all_managed_with<R, RF, W, WF>(read: R, write: W) -> Result<usize>
where
    R: Fn() -> RF,
    RF: Future<Output = Result<String>>,
    W: Fn(String, String) -> WF,
    WF: Future<Output = Result<()>>,
{
    let (_, count) = hosts_file::without_all_managed(&read().await?);
    if count > 0 {
        edit_with(read, write, |current| hosts_file::without_all_managed(current).0).await?;
    }
    Ok(count)
}

async fn edit(change: impl Fn(&str) -> String) -> Result<()> {
    edit_with(
        read_hosts,
        |read, next| async move { elevate::write_hosts(&read, &next).await },
        change,
    )
    .await
}

async fn edit_with<R, RF, W, WF>(read: R, write: W, change: impl Fn(&str) -> String) -> Result<()>
where
    R: Fn() -> RF,
    RF: Future<Output = Result<String>>,
    W: Fn(String, String) -> WF,
    WF: Future<Output = Result<()>>,
{
    let mut attempt = 1;
    loop {
        let current = read().await?;
        let next = change(&current);
        if next == current {
            return Ok(());
        }
        match write(current, next).await {
            Err(e) if e.downcast_ref::<elevate::HostsChanged>().is_some() && attempt < EDIT_ATTEMPTS => {
                tracing::info!("hosts file changed while waiting for approval; re-reading");
                attempt += 1;
            }
            outcome => return outcome,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_either_resolvable_or_reported_as_not() {
        let names: Vec<String> = ["shop.test", "*.shop.test", "www.shop.test"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(resolvable(&names), vec!["shop.test", "www.shop.test"]);
        assert_eq!(unresolvable(&names), vec!["*.shop.test"]);
    }

    use std::sync::Mutex;

    async fn run_edit(
        reads: &[&str],
        outcomes: Vec<Result<()>>,
        change: impl Fn(&str) -> String,
    ) -> (Result<()>, Vec<(String, String)>) {
        let reads = Mutex::new(reads.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>());
        let outcomes = Mutex::new(outcomes);
        let writes = Mutex::new(Vec::new());
        let reads = &reads;
        let result = edit_with(
            move || async move { Ok(reads.lock().unwrap().remove(0)) },
            |read, next| {
                writes.lock().unwrap().push((read, next));
                let outcome = outcomes.lock().unwrap().remove(0);
                async move { outcome }
            },
            change,
        )
        .await;
        (result, writes.into_inner().unwrap())
    }

    fn add_b(current: &str) -> String {
        hosts_file::with_entries(current, &["b.test".to_owned()])
    }

    #[tokio::test]
    async fn a_change_made_while_waiting_is_kept_and_approval_is_asked_again() {
        let before = "127.0.0.1 localhost\n";
        let meanwhile = "127.0.0.1 localhost\n10.0.0.5 added-meanwhile\n";
        let (result, writes) = run_edit(
            &[before, meanwhile],
            vec![Err(elevate::HostsChanged.into()), Ok(())],
            add_b,
        )
        .await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[1].0, meanwhile, "the second write says what it read");
        assert!(writes[1].1.contains("10.0.0.5 added-meanwhile"), "{}", writes[1].1);
        assert!(writes[1].1.contains("b.test"), "{}", writes[1].1);
    }

    #[tokio::test]
    async fn uninstalling_removes_kaarrots_lines_and_asks_nothing_when_there_are_none() {
        use std::sync::{Arc, Mutex};
        async fn run(file: &'static str) -> (usize, Vec<String>) {
            let writes = Arc::new(Mutex::new(Vec::new()));
            let recorded = Arc::clone(&writes);
            let count = remove_all_managed_with(
                move || async move { Ok(file.to_owned()) },
                move |_read, next| {
                    recorded.lock().unwrap().push(next);
                    async { Ok(()) }
                },
            )
            .await
            .unwrap();
            let writes = writes.lock().unwrap().clone();
            (count, writes)
        }

        let (count, writes) = run(
            "127.0.0.1 localhost\n127.0.0.1\tshop.test\t# kaarrot\n127.0.0.1\twww.shop.test\t# kaarrot\n",
        )
        .await;
        assert_eq!(count, 2);
        assert_eq!(writes, vec!["127.0.0.1 localhost\n".to_owned()]);

        let (count, writes) = run("127.0.0.1 localhost\n127.0.0.1 shop.test\n").await;
        assert_eq!(count, 0);
        assert!(writes.is_empty(), "a write (and its approval prompt) for nothing");
    }

    #[tokio::test]
    async fn a_file_that_keeps_changing_is_left_alone_after_one_retry() {
        let (result, writes) = run_edit(
            &["a\n", "b\n"],
            vec![Err(elevate::HostsChanged.into()), Err(elevate::HostsChanged.into())],
            add_b,
        )
        .await;
        let err = result.unwrap_err();
        assert!(err.downcast_ref::<elevate::HostsChanged>().is_some(), "{err}");
        assert_eq!(writes.len(), 2, "one retry, no more prompts");
    }

    #[tokio::test]
    async fn other_failures_are_not_retried() {
        let (result, writes) =
            run_edit(&["a\n"], vec![Err(anyhow::anyhow!("declined"))], add_b).await;
        assert!(result.is_err());
        assert_eq!(writes.len(), 1);
    }

    #[tokio::test]
    async fn an_edit_that_changes_nothing_asks_for_nothing() {
        let (result, writes) = run_edit(&["a\n"], vec![], |c| c.to_owned()).await;
        assert!(result.is_ok());
        assert!(writes.is_empty());
    }
}
