use std::path::PathBuf;

pub const BUNDLE_IDENTIFIER: &str = "com.kaarrot.app";

pub fn app_data_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|base| base.data_local_dir().join(BUNDLE_IDENTIFIER))
}

pub fn log_dir() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("logs"))
}

pub fn daemon_log_file() -> Option<PathBuf> {
    log_dir().map(|dir| dir.join("kaarrotd.log"))
}

pub fn previous_daemon_log_file() -> Option<PathBuf> {
    log_dir().map(|dir| dir.join("kaarrotd.old.log"))
}
