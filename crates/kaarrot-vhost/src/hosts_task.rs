use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};

use crate::pure::hosts_file;

const APPLY_TIMEOUT: Duration = Duration::from_secs(15);

const POLL: Duration = Duration::from_millis(100);

#[must_use]
pub fn task_name(user: &str) -> String {
    format!(r"\Kaarrot\Hosts entries ({user})")
}

#[must_use]
pub fn request_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|dir| {
            PathBuf::from(dir)
                .join(kaarrot_platform::ctx::BUNDLE_IDENTIFIER)
                .join("hosts-request.txt")
        })
}

pub async fn apply(new_content: &str) -> Result<bool> {
    let (Some(request), Ok(user)) = (request_path(), std::env::var("USERNAME")) else {
        return Ok(false);
    };
    apply_with(
        &request,
        &task_name(&user),
        &unique(hosts_file::managed_names(new_content)),
        schtasks,
        &crate::hosts::hosts_path(),
        APPLY_TIMEOUT,
    )
    .await
}

async fn apply_with<S, SF>(
    request: &Path,
    task: &str,
    names: &[String],
    schtasks: S,
    hosts: &Path,
    timeout: Duration,
) -> Result<bool>
where
    S: Fn(Vec<String>) -> SF,
    SF: Future<Output = Result<bool>>,
{
    let args = |verb: &str| vec![verb.to_owned(), "/TN".to_owned(), task.to_owned()];
    if !schtasks(args("/Query")).await? {
        return Ok(false);
    }

    if let Some(dir) = request.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut body = names.join("\n");
    body.push('\n');
    let partial = request.with_extension("txt.partial");
    tokio::fs::write(&partial, body).await?;
    tokio::fs::rename(&partial, request).await?;

    if !schtasks(args("/Run")).await? {
        return Err(anyhow!("the hosts task could not be started"));
    }
    let deadline = Instant::now() + timeout;
    loop {
        let current = tokio::fs::read_to_string(hosts).await?;
        if hosts_file::managed_names(&current) == names {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Err(anyhow!(
                "the hosts task did not apply the change within {} s",
                timeout.as_secs()
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

fn unique(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

async fn schtasks(args: Vec<String>) -> Result<bool> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let mut command = tokio::process::Command::new(PathBuf::from(root).join(r"System32\schtasks.exe"));
    command
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    Ok(command.status().await?.success())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Calls = Arc<Mutex<Vec<String>>>;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    fn fake(
        exists: bool,
        starts: bool,
        applies: bool,
        request: PathBuf,
        hosts: PathBuf,
    ) -> (impl Fn(Vec<String>) -> std::future::Ready<Result<bool>>, Calls) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let run = move |args: Vec<String>| {
            seen.lock().unwrap().push(args[0].clone());
            let answer = match args[0].as_str() {
                "/Query" => exists,
                "/Run" => {
                    if starts && applies {
                        let wanted = std::fs::read_to_string(&request).unwrap();
                        let mut file: String = std::fs::read_to_string(&hosts)
                            .unwrap()
                            .lines()
                            .filter(|l| !l.contains("# kaarrot"))
                            .map(|l| format!("{l}\n"))
                            .collect();
                        for name in wanted.lines().filter(|l| !l.is_empty()) {
                            file.push_str(&format!("127.0.0.1\t{name}\t# kaarrot\n"));
                        }
                        std::fs::write(&hosts, file).unwrap();
                    }
                    starts
                }
                other => panic!("unexpected schtasks verb {other}"),
            };
            std::future::ready(Ok(answer))
        };
        (run, calls)
    }

    fn scratch() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let request = dir.path().join("app").join("hosts-request.txt");
        let hosts = dir.path().join("hosts");
        std::fs::write(&hosts, "127.0.0.1\tlocalhost\n").unwrap();
        (dir, request, hosts)
    }

    #[tokio::test]
    async fn without_a_task_nothing_is_done_and_the_caller_asks_instead() {
        let (_dir, request, hosts) = scratch();
        let (run, calls) = fake(false, true, true, request.clone(), hosts.clone());
        let done = apply_with(&request, "t", &names(&["shop.test"]), run, &hosts, Duration::from_secs(1))
            .await
            .unwrap();
        assert!(!done);
        assert_eq!(*calls.lock().unwrap(), vec!["/Query".to_owned()]);
        assert!(!request.exists(), "a request was written for a task that is not there");
    }

    #[tokio::test]
    async fn the_task_applies_the_names_and_the_wait_sees_them() {
        let (_dir, request, hosts) = scratch();
        let (run, calls) = fake(true, true, true, request.clone(), hosts.clone());
        let wanted = names(&["shop.test", "www.shop.test"]);
        let done = apply_with(&request, "t", &wanted, run, &hosts, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(done);
        assert_eq!(*calls.lock().unwrap(), vec!["/Query".to_owned(), "/Run".to_owned()]);
        assert_eq!(std::fs::read_to_string(&request).unwrap(), "shop.test\nwww.shop.test\n");
        assert_eq!(hosts_file::managed_names(&std::fs::read_to_string(&hosts).unwrap()), wanted);
    }

    #[tokio::test]
    async fn a_task_that_fails_to_start_or_never_applies_is_an_error() {
        let (_dir, request, hosts) = scratch();
        let (run, _) = fake(true, false, false, request.clone(), hosts.clone());
        let err = apply_with(&request, "t", &names(&["a.test"]), run, &hosts, Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("could not be started"), "{err}");

        let (run, _) = fake(true, true, false, request.clone(), hosts.clone());
        let err = apply_with(&request, "t", &names(&["a.test"]), run, &hosts, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("did not apply"), "{err}");
    }

    #[test]
    fn the_task_and_request_names_are_the_shared_contract() {
        assert_eq!(task_name("alice"), r"\Kaarrot\Hosts entries (alice)");
        if let Some(path) = request_path() {
            assert!(path.ends_with(r"com.kaarrot.app\hosts-request.txt"), "{}", path.display());
        }
        assert_eq!(unique(names(&["a.test", "b.test", "a.test"])), names(&["a.test", "b.test"]));
    }
}
