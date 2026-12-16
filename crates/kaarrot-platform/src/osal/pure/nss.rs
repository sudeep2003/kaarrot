use std::path::{Path, PathBuf};

use crate::osal::pure::firefox;

pub const NICKNAME: &str = "Kaarrot Local CA";

pub const TRUST_FLAGS: &str = "C,,";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NssDb {
    Sql(PathBuf),
}

impl NssDb {
    #[must_use]
    pub fn dir(&self) -> &Path {
        match self {
            Self::Sql(p) => p,
        }
    }

    #[must_use]
    pub fn db_arg(&self) -> String {
        match self {
            Self::Sql(p) => format!("sql:{}", p.display()),
        }
    }
}

#[must_use]
pub fn add_args(db: &NssDb, ca_path: &Path) -> Vec<String> {
    vec![
        "-d".to_owned(),
        db.db_arg(),
        "-A".to_owned(),
        "-n".to_owned(),
        NICKNAME.to_owned(),
        "-t".to_owned(),
        TRUST_FLAGS.to_owned(),
        "-i".to_owned(),
        ca_path.display().to_string(),
    ]
}

#[must_use]
pub fn delete_args(db: &NssDb) -> Vec<String> {
    vec![
        "-d".to_owned(),
        db.db_arg(),
        "-D".to_owned(),
        "-n".to_owned(),
        NICKNAME.to_owned(),
    ]
}

#[must_use]
pub fn list_pem_args(db: &NssDb) -> Vec<String> {
    vec![
        "-d".to_owned(),
        db.db_arg(),
        "-L".to_owned(),
        "-n".to_owned(),
        NICKNAME.to_owned(),
        "-a".to_owned(),
    ]
}

#[must_use]
pub fn init_args(dir: &Path) -> Vec<String> {
    vec![
        "-d".to_owned(),
        format!("sql:{}", dir.display()),
        "-N".to_owned(),
        "--empty-password".to_owned(),
    ]
}

#[must_use]
pub fn pki_nssdb_dir(home: &Path) -> PathBuf {
    home.join(".pki/nssdb")
}

#[must_use]
pub fn pki_nssdb_candidates(
    home: &Path,
    snap_apps: &[String],
    flatpak_apps: &[String],
) -> Vec<PathBuf> {
    let mut out = vec![pki_nssdb_dir(home)];
    let snap_root = home.join("snap");
    for app in snap_apps {
        out.push(snap_root.join(app).join("common/.pki/nssdb"));
        out.push(snap_root.join(app).join("current/.pki/nssdb"));
    }
    let flatpak_root = home.join(".var/app");
    for app in flatpak_apps {
        out.push(flatpak_root.join(app).join(".pki/nssdb"));
    }
    out
}

#[must_use]
pub fn firefox_root_candidates(
    home: &Path,
    snap_apps: &[String],
    flatpak_apps: &[String],
) -> Vec<PathBuf> {
    let mut out = vec![home.join(".mozilla/firefox")];
    let snap_root = home.join("snap");
    for app in snap_apps {
        out.push(snap_root.join(app).join("common/.mozilla/firefox"));
        out.push(snap_root.join(app).join("current/.mozilla/firefox"));
    }
    let flatpak_root = home.join(".var/app");
    for app in flatpak_apps {
        out.push(flatpak_root.join(app).join(".mozilla/firefox"));
    }
    out
}

#[must_use]
pub fn macos_firefox_root(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Firefox")
}

#[must_use]
pub fn certutil_candidates_linux() -> Vec<PathBuf> {
    vec![PathBuf::from("/usr/bin/certutil")]
}

#[must_use]
pub fn certutil_candidates_macos() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/opt/homebrew/bin/certutil"),
        PathBuf::from("/usr/local/bin/certutil"),
        PathBuf::from("/opt/homebrew/opt/nss/bin/certutil"),
        PathBuf::from("/usr/local/opt/nss/bin/certutil"),
        PathBuf::from("/opt/local/bin/certutil"),
    ]
}

#[must_use]
pub fn firefox_profile_dirs(profiles_root: &Path, profiles_ini_text: &str) -> Vec<PathBuf> {
    firefox::parse_profiles_ini(profiles_ini_text)
        .into_iter()
        .map(|p| {
            if p.is_relative {
                profiles_root.join(p.path)
            } else {
                PathBuf::from(p.path)
            }
        })
        .collect()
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

    fn home() -> PathBuf {
        PathBuf::from("/home/alice")
    }

    #[test]
    fn add_args_uses_c_flag_and_sql_prefix() {
        let db = NssDb::Sql(PathBuf::from("/home/alice/.pki/nssdb"));
        let args = add_args(&db, Path::new("/data/ca.cert.pem"));
        assert_eq!(
            args,
            vec![
                "-d",
                "sql:/home/alice/.pki/nssdb",
                "-A",
                "-n",
                "Kaarrot Local CA",
                "-t",
                "C,,",
                "-i",
                "/data/ca.cert.pem",
            ]
        );
    }

    #[test]
    fn delete_and_list_and_init_args() {
        let db = NssDb::Sql(PathBuf::from("/db"));
        assert_eq!(
            delete_args(&db),
            vec!["-d", "sql:/db", "-D", "-n", "Kaarrot Local CA"]
        );
        assert_eq!(
            list_pem_args(&db),
            vec!["-d", "sql:/db", "-L", "-n", "Kaarrot Local CA", "-a"]
        );
        assert_eq!(
            init_args(Path::new("/db")),
            vec!["-d", "sql:/db", "-N", "--empty-password"]
        );
    }

    #[test]
    fn pki_candidates_cover_native_snap_both_roots_and_flatpak() {
        let got = pki_nssdb_candidates(
            &home(),
            &["firefox".to_owned(), "chromium".to_owned()],
            &["com.brave.Browser".to_owned()],
        );
        assert_eq!(got[0], PathBuf::from("/home/alice/.pki/nssdb"));
        assert!(got.contains(&PathBuf::from(
            "/home/alice/snap/chromium/common/.pki/nssdb"
        )));
        assert!(got.contains(&PathBuf::from(
            "/home/alice/snap/chromium/current/.pki/nssdb"
        )));
        assert!(got.contains(&PathBuf::from(
            "/home/alice/.var/app/com.brave.Browser/.pki/nssdb"
        )));
    }

    #[test]
    fn firefox_roots_cover_native_snap_common_and_flatpak() {
        let got = firefox_root_candidates(
            &home(),
            &["firefox".to_owned()],
            &["org.mozilla.firefox".to_owned()],
        );
        assert_eq!(got[0], PathBuf::from("/home/alice/.mozilla/firefox"));
        assert!(got.contains(&PathBuf::from(
            "/home/alice/snap/firefox/common/.mozilla/firefox"
        )));
        assert!(got.contains(&PathBuf::from(
            "/home/alice/.var/app/org.mozilla.firefox/.mozilla/firefox"
        )));
    }

    #[test]
    fn firefox_profile_dirs_joins_relative_against_root() {
        let ini = "[Profile0]\nIsRelative=1\nPath=abc.default\n";
        let dirs = firefox_profile_dirs(Path::new("/home/alice/.mozilla/firefox"), ini);
        assert_eq!(
            dirs,
            vec![PathBuf::from("/home/alice/.mozilla/firefox/abc.default")]
        );
    }

    #[test]
    fn firefox_profile_dirs_keeps_absolute_paths() {
        let ini = "[Profile0]\nIsRelative=0\nPath=/custom/profile\n";
        let dirs = firefox_profile_dirs(Path::new("/home/alice/.mozilla/firefox"), ini);
        assert_eq!(dirs, vec![PathBuf::from("/custom/profile")]);
    }

    #[test]
    fn certutil_candidates_linux_is_usr_bin_only() {
        assert_eq!(
            certutil_candidates_linux(),
            vec![PathBuf::from("/usr/bin/certutil")]
        );
    }

    #[test]
    fn certutil_candidates_macos_cover_homebrew_kegs_and_macports_in_order() {
        assert_eq!(
            certutil_candidates_macos(),
            vec![
                PathBuf::from("/opt/homebrew/bin/certutil"),
                PathBuf::from("/usr/local/bin/certutil"),
                PathBuf::from("/opt/homebrew/opt/nss/bin/certutil"),
                PathBuf::from("/usr/local/opt/nss/bin/certutil"),
                PathBuf::from("/opt/local/bin/certutil"),
            ]
        );
    }

    #[test]
    fn no_snap_or_flatpak_apps_yields_native_only() {
        assert_eq!(pki_nssdb_candidates(&home(), &[], &[]).len(), 1);
        assert_eq!(firefox_root_candidates(&home(), &[], &[]).len(), 1);
    }
}
