use std::path::{Path, PathBuf};

use crate::osal::paths::PlatformDirs;

pub const PORTABLE_MARKER: &str = "kaarrot.portable";

pub const PORTABLE_DATA_DIR: &str = "data";

mod subdir {
    pub const CONFIG: &str = "config";
    pub const DATA: &str = "data";
    pub const STATE: &str = "state";
    pub const CACHE: &str = "cache";
    pub const RUNTIME: &str = "runtime";
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RootInputs<'a> {
    pub explicit: Option<&'a Path>,
    pub exe_dir: Option<&'a Path>,
    pub portable_marker: bool,
    pub configured: Option<&'a Path>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootChoice {
    Explicit(PathBuf),
    Portable(PathBuf),
    Configured(PathBuf),
    OsDefault,
}

impl RootChoice {
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Explicit(p) | Self::Portable(p) | Self::Configured(p) => Some(p),
            Self::OsDefault => None,
        }
    }

    #[must_use]
    pub const fn is_portable(&self) -> bool {
        matches!(self, Self::Portable(_))
    }
}

#[must_use]
pub fn choose_root(inputs: &RootInputs<'_>) -> RootChoice {
    if let Some(explicit) = inputs.explicit {
        return RootChoice::Explicit(explicit.to_path_buf());
    }
    if inputs.portable_marker {
        if let Some(exe_dir) = inputs.exe_dir {
            return RootChoice::Portable(exe_dir.to_path_buf());
        }
    }
    if let Some(configured) = inputs.configured {
        return RootChoice::Configured(configured.to_path_buf());
    }
    RootChoice::OsDefault
}

#[must_use]
pub fn layout(root: &Path) -> PlatformDirs {
    PlatformDirs {
        config: root.join(subdir::CONFIG),
        data: root.join(subdir::DATA),
        state: root.join(subdir::STATE),
        cache: root.join(subdir::CACHE),
        runtime: root.join(subdir::RUNTIME),
    }
}

#[must_use]
pub const fn is_portable_layout(marker_file_exists: bool, data_dir_exists: bool) -> bool {
    marker_file_exists || data_dir_exists
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn explicit_beats_every_other_source() {
        let explicit = p(r"D:\override");
        let exe = p(r"E:\Kaarrot");
        let configured = p(r"F:\configured");
        let choice = choose_root(&RootInputs {
            explicit: Some(&explicit),
            exe_dir: Some(&exe),
            portable_marker: true,
            configured: Some(&configured),
        });
        assert_eq!(choice, RootChoice::Explicit(explicit));
        assert!(!choice.is_portable(), "an override is not a portable root");
    }

    #[test]
    fn portable_marker_beats_configured_root() {
        let exe = p(r"E:\Kaarrot");
        let configured = p(r"F:\configured");
        let choice = choose_root(&RootInputs {
            explicit: None,
            exe_dir: Some(&exe),
            portable_marker: true,
            configured: Some(&configured),
        });
        assert_eq!(choice, RootChoice::Portable(exe));
        assert!(choice.is_portable());
    }

    #[test]
    fn configured_root_wins_when_not_portable() {
        let configured = p(r"D:\kaarrot");
        let choice = choose_root(&RootInputs {
            explicit: None,
            exe_dir: Some(&p(r"C:\Program Files\Kaarrot")),
            portable_marker: false,
            configured: Some(&configured),
        });
        assert_eq!(choice, RootChoice::Configured(configured));
        assert!(!choice.is_portable());
    }

    #[test]
    fn nothing_specified_falls_back_to_os_default() {
        assert_eq!(choose_root(&RootInputs::default()), RootChoice::OsDefault);
        assert_eq!(RootChoice::OsDefault.path(), None);
    }

    #[test]
    fn portable_marker_without_exe_dir_falls_through() {
        let configured = p(r"D:\kaarrot");
        assert_eq!(
            choose_root(&RootInputs {
                explicit: None,
                exe_dir: None,
                portable_marker: true,
                configured: Some(&configured),
            }),
            RootChoice::Configured(configured)
        );
        assert_eq!(
            choose_root(&RootInputs {
                explicit: None,
                exe_dir: None,
                portable_marker: true,
                configured: None,
            }),
            RootChoice::OsDefault
        );
    }

    #[test]
    fn layout_puts_every_directory_under_one_root() {
        let root = p(r"E:\Kaarrot");
        let dirs = layout(&root);
        for dir in [
            &dirs.config,
            &dirs.data,
            &dirs.state,
            &dirs.cache,
            &dirs.runtime,
        ] {
            assert!(dir.starts_with(&root), "{} escaped the root", dir.display());
        }
    }

    #[test]
    fn layout_directories_are_distinct() {
        let dirs = layout(&p(r"E:\Kaarrot"));
        let all = [
            &dirs.config,
            &dirs.data,
            &dirs.state,
            &dirs.cache,
            &dirs.runtime,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in all.iter().skip(i + 1) {
                assert_ne!(a, b, "two directories collided");
            }
        }
    }

    #[test]
    fn either_portable_signal_is_enough() {
        assert!(is_portable_layout(true, false), "marker file alone");
        assert!(is_portable_layout(false, true), "data dir alone");
        assert!(is_portable_layout(true, true));
        assert!(!is_portable_layout(false, false));
    }

    #[test]
    fn choice_path_returns_the_selected_root() {
        let root = p(r"E:\Kaarrot");
        assert_eq!(
            RootChoice::Portable(root.clone()).path(),
            Some(root.as_path())
        );
        assert_eq!(
            RootChoice::Explicit(root.clone()).path(),
            Some(root.as_path())
        );
        assert_eq!(
            RootChoice::Configured(root.clone()).path(),
            Some(root.as_path())
        );
    }
}
