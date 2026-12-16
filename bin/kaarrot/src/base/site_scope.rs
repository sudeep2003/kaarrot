use std::path::{Path, PathBuf};
use std::time::Duration;

use kaarrot_core::domain::PhpVersion;
use kaarrot_ipc::base::{Request, Response};
use kaarrot_platform::PlatformDirs;

use crate::base::shim::cli_binary;
use crate::base::transport;

const SITE_LOOKUP_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Debug)]
pub struct SiteScope {
    pub site_name: String,
    pub php_bin: PathBuf,
    pub php_minor: String,
    pub served_root: Option<PathBuf>,
}

#[derive(Debug)]
pub enum ScopeResolution {
    Scoped(SiteScope),
    MatchedPhpMissing {
        php_version: PhpVersion,
    },
    NoScope {
        daemon_unavailable: bool,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct DaemonUnavailable;

#[derive(Debug, PartialEq, Eq)]
pub enum NamedScopeError {
    NotFound,
    PhpMissing {
        php_version: PhpVersion,
    },
    DaemonUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    name: String,
    document_root: PathBuf,
    served_root: Option<PathBuf>,
    php: PhpVersion,
}

#[must_use]
pub fn site_scope(dirs: &PlatformDirs, cwd: &Path) -> ScopeResolution {
    let Ok(candidates) = candidates(dirs) else {
        return ScopeResolution::NoScope {
            daemon_unavailable: true,
        };
    };
    let Some(hit) = match_site(cwd, &candidates) else {
        return ScopeResolution::NoScope {
            daemon_unavailable: false,
        };
    };
    match scope_from(dirs, &hit) {
        Ok(scope) => ScopeResolution::Scoped(scope),
        Err(php_version) => ScopeResolution::MatchedPhpMissing { php_version },
    }
}

pub fn site_scope_by_name(dirs: &PlatformDirs, name: &str) -> Result<SiteScope, NamedScopeError> {
    let candidates =
        candidates(dirs).map_err(|DaemonUnavailable| NamedScopeError::DaemonUnavailable)?;
    let wanted = name.to_lowercase();
    let hit = candidates
        .into_iter()
        .find(|c| c.name == wanted)
        .ok_or(NamedScopeError::NotFound)?;
    scope_from(dirs, &hit).map_err(|php_version| NamedScopeError::PhpMissing { php_version })
}

fn candidates(dirs: &PlatformDirs) -> Result<Vec<Candidate>, DaemonUnavailable> {
    let sock = dirs.runtime.join("kaarrot.sock");
    let sites = list_sites_with_timeout(&sock).ok_or(DaemonUnavailable)?;
    Ok(sites
        .iter()
        .filter_map(|entry| {
            let document_root = std::fs::canonicalize(entry.site.document_root()).ok()?;
            let served_root = std::fs::canonicalize(entry.site.served_root()).ok();
            Some(Candidate {
                name: entry.site.name().to_owned(),
                document_root,
                served_root,
                php: entry.site.php(),
            })
        })
        .collect())
}

pub fn warn_daemon_unavailable() {
    eprintln!(
        "kaarrot: warning: could not reach the kaarrot daemon to check for a site-pinned PHP \
         version — using the global default"
    );
}

fn scope_from(dirs: &PlatformDirs, hit: &Candidate) -> Result<SiteScope, PhpVersion> {
    let minor = hit.php.to_string();
    let php_bin = cli_binary(dirs, &minor);
    if php_bin.is_file() {
        Ok(SiteScope {
            site_name: hit.name.clone(),
            php_bin,
            php_minor: minor,
            served_root: hit.served_root.clone(),
        })
    } else {
        Err(hit.php)
    }
}

fn list_sites_with_timeout(sock: &Path) -> Option<Vec<kaarrot_ipc::base::SiteEntry>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let outcome = rt.block_on(async {
        tokio::time::timeout(
            SITE_LOOKUP_TIMEOUT,
            transport::exchange_at(sock, &Request::ListSites),
        )
        .await
    });
    match outcome {
        Ok(Ok(Response::Sites { sites })) => Some(sites),
        _ => None,
    }
}

fn match_site(cwd: &Path, candidates: &[Candidate]) -> Option<Candidate> {
    candidates
        .iter()
        .filter(|c| cwd.starts_with(&c.document_root))
        .max_by_key(|c| c.document_root.as_os_str().len())
        .cloned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn php(major: u8, minor: u8) -> PhpVersion {
        PhpVersion::new(major, minor)
    }

    fn candidate(name: &str, root: &str, version: PhpVersion) -> Candidate {
        Candidate {
            name: name.to_owned(),
            document_root: PathBuf::from(root),
            served_root: Some(PathBuf::from(root)),
            php: version,
        }
    }

    fn candidate_with_subpath(
        name: &str,
        document_root: &str,
        served: &str,
        version: PhpVersion,
    ) -> Candidate {
        Candidate {
            name: name.to_owned(),
            document_root: PathBuf::from(document_root),
            served_root: Some(PathBuf::from(served)),
            php: version,
        }
    }

    fn dirs_at(tmp: &Path) -> PlatformDirs {
        PlatformDirs {
            config: tmp.join("c"),
            data: tmp.join("d"),
            state: tmp.join("s"),
            cache: tmp.join("ca"),
            runtime: tmp.join("r"),
        }
    }

    #[test]
    fn match_site_finds_exact_root() {
        let candidates = vec![candidate("blog", "/srv/blog", php(8, 3))];
        let hit = match_site(Path::new("/srv/blog"), &candidates).unwrap();
        assert_eq!(hit.document_root, PathBuf::from("/srv/blog"));
        assert_eq!(hit.name, "blog");
        assert_eq!(hit.php, php(8, 3));
    }

    #[test]
    fn match_site_finds_nested_cwd() {
        let candidates = vec![candidate("blog", "/srv/blog", php(8, 3))];
        let hit = match_site(Path::new("/srv/blog/wp-content/themes"), &candidates).unwrap();
        assert_eq!(hit.document_root, PathBuf::from("/srv/blog"));
    }

    #[test]
    fn match_site_prefers_more_specific_nested_site() {
        let candidates = vec![
            candidate("srv", "/srv", php(8, 1)),
            candidate("blog", "/srv/blog", php(8, 3)),
        ];
        let hit = match_site(Path::new("/srv/blog/wp-admin"), &candidates).unwrap();
        assert_eq!(hit.name, "blog");
        assert_eq!(hit.php, php(8, 3));
    }

    #[test]
    fn match_site_matches_the_project_root_of_a_subpath_served_site() {
        let candidates = vec![candidate_with_subpath(
            "my-app",
            "/srv/my-app",
            "/srv/my-app/public",
            php(8, 3),
        )];
        let hit = match_site(Path::new("/srv/my-app"), &candidates).unwrap();
        assert_eq!(hit.name, "my-app");
        assert_eq!(hit.php, php(8, 3));
        assert_eq!(
            hit.served_root,
            Some(PathBuf::from("/srv/my-app/public")),
            "the served root still travels through for wp's --path="
        );

        let hit = match_site(Path::new("/srv/my-app/public"), &candidates).unwrap();
        assert_eq!(hit.name, "my-app");
    }

    #[test]
    fn match_site_none_outside_any_site() {
        let candidates = vec![candidate("blog", "/srv/blog", php(8, 3))];
        assert_eq!(match_site(Path::new("/home/dev/other"), &candidates), None);
    }

    #[test]
    fn match_site_resolves_symlinked_cwd_once_canonicalized() {
        let tmp = tempfile::tempdir().unwrap();
        let real_root = tmp.path().join("real-site");
        std::fs::create_dir(&real_root).unwrap();
        let link = tmp.path().join("link-to-site");
        std::os::unix::fs::symlink(&real_root, &link).unwrap();

        let canonical_root = std::fs::canonicalize(&real_root).unwrap();
        let canonical_cwd = std::fs::canonicalize(&link).unwrap();

        let candidates = vec![Candidate {
            name: "real-site".to_owned(),
            document_root: canonical_root.clone(),
            served_root: Some(canonical_root.clone()),
            php: php(8, 4),
        }];
        let hit = match_site(&canonical_cwd, &candidates).unwrap();
        assert_eq!(hit.document_root, canonical_root);
    }

    #[test]
    fn site_scope_falls_back_to_no_scope_when_daemon_unreachable() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        let cwd = std::fs::canonicalize(tmp.path()).unwrap();
        assert!(matches!(
            site_scope(&dirs, &cwd),
            ScopeResolution::NoScope {
                daemon_unavailable: true
            }
        ));
    }

    #[test]
    fn site_scope_by_name_errors_when_daemon_unreachable() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_at(tmp.path());
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        assert!(matches!(
            site_scope_by_name(&dirs, "blog"),
            Err(NamedScopeError::DaemonUnavailable)
        ));
    }
}
