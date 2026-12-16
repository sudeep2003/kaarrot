use std::path::PathBuf;

use crate::osal::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformDirs {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub runtime: PathBuf,
}

impl PlatformDirs {
    #[must_use]
    pub fn for_user(home: &std::path::Path, uid: u32) -> Self {
        let runtime = PathBuf::from(format!("/tmp/kaarrot-{uid}"));
        #[cfg(target_os = "macos")]
        {
            let app = home
                .join("Library")
                .join("Application Support")
                .join("io.kaarrot.Kaarrot");
            let cache = home.join("Library").join("Caches").join("io.kaarrot.Kaarrot");
            Self {
                config: app.clone(),
                data: app.clone(),
                state: app,
                cache,
                runtime,
            }
        }
        #[cfg(target_os = "linux")]
        {
            Self {
                config: home.join(".config").join("kaarrot"),
                data: home.join(".local").join("share").join("kaarrot"),
                state: home.join(".local").join("state").join("kaarrot"),
                cache: home.join(".cache").join("kaarrot"),
                runtime,
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Self {
                config: home.join(".config").join("kaarrot"),
                data: home.join(".local").join("share").join("kaarrot"),
                state: home.join(".local").join("state").join("kaarrot"),
                cache: home.join(".cache").join("kaarrot"),
                runtime,
            }
        }
    }
}

pub trait Paths {
    fn resolve(&self) -> Result<PlatformDirs, PlatformError>;
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod for_user_tests {
    use super::PlatformDirs;
    use crate::osal::{ActivePaths, Paths};

    #[test]
    fn for_user_layout_matches_resolve_for_current_home() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        #[cfg(not(target_os = "macos"))]
        for v in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
        ] {
            if std::env::var_os(v).is_some() {
                return;
            }
        }
        let home = std::path::PathBuf::from(home);
        let r = ActivePaths::new().resolve().expect("resolve current dirs");
        let f = PlatformDirs::for_user(&home, 0);
        assert_eq!(f.config, r.config, "config dir");
        assert_eq!(f.data, r.data, "data dir");
        assert_eq!(f.cache, r.cache, "cache dir");
        assert_eq!(f.state, r.state, "state dir");
    }
}
