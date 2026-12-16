#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use kaarrot_core::domain::PhpVersion;
use kaarrot_php::base::pure::fpm_conf::render_fpm_conf;
use kaarrot_php::base::{Listen, PoolConfig};
use kaarrot_platform::PlatformDirs;

fn joined(dir: &Path, name: &str) -> String {
    dir.join(name).display().to_string()
}

fn dirs() -> PlatformDirs {
    PlatformDirs {
        config: PathBuf::from("/kaarrot/cfg"),
        data: PathBuf::from("/kaarrot/data"),
        state: PathBuf::from("/kaarrot/state"),
        cache: PathBuf::from("/kaarrot/cache"),
        runtime: PathBuf::from("/kaarrot/run"),
    }
}

fn preamble(dirs: &PlatformDirs) -> String {
    format!(
        "[global]\n\
         pid = {pid}\n\
         error_log = {log}\n\
         daemonize = no\n\
         \n\
         [kaarrot-8.3]\n\
         listen = /kaarrot/run/fpm-8.3-1234.sock\n",
        pid = joined(&dirs.state, "fpm-8.3-1234.pid"),
        log = joined(&dirs.state, "fpm-8.3-1234.log"),
    )
}

#[test]
fn dev_defaults_unix_renders_exact() {
    let dirs = dirs();
    let v = PhpVersion::new(8, 3);
    let listen = Listen::UnixSocket(PathBuf::from("/kaarrot/run/fpm-8.3-1234.sock"));
    let cfg = PoolConfig::dev_defaults(v, listen, &dirs, 1234);

    let want = format!(
        "{}\
pm = ondemand
pm.max_children = 16
clear_env = no
catch_workers_output = yes
",
        preamble(&dirs)
    );
    assert_eq!(render_fpm_conf(&cfg), want);
}

#[test]
fn overridden_max_children_renders_exact() {
    let dirs = dirs();
    let v = PhpVersion::new(8, 3);
    let listen = Listen::UnixSocket(PathBuf::from("/kaarrot/run/fpm-8.3-1234.sock"));
    let mut cfg = PoolConfig::dev_defaults(v, listen, &dirs, 1234);
    cfg.max_children = 32;

    let want = format!(
        "{}\
pm = ondemand
pm.max_children = 32
clear_env = no
catch_workers_output = yes
",
        preamble(&dirs)
    );
    assert_eq!(render_fpm_conf(&cfg), want);
}

#[test]
fn settings_and_directives_render_exact() {
    let dirs = dirs();
    let v = PhpVersion::new(8, 3);
    let listen = Listen::UnixSocket(PathBuf::from("/kaarrot/run/fpm-8.3-1234.sock"));
    let mut cfg = PoolConfig::dev_defaults(v, listen, &dirs, 1234);
    cfg.ini = vec![
        ("display_errors".to_string(), "On".to_string()),
        ("memory_limit".to_string(), "1G".to_string()),
    ];
    cfg.directives = vec![
        ("opcache.enable".to_string(), "1".to_string()),
        ("xdebug.mode".to_string(), "debug".to_string()),
        ("extension".to_string(), "/evil.so".to_string()),
        ("bad name".to_string(), "x".to_string()),
    ];

    let want = format!(
        "{}\
pm = ondemand
pm.max_children = 16
clear_env = no
catch_workers_output = yes
php_flag[display_errors] = On
php_value[memory_limit] = 1G
php_value[opcache.enable] = 1
php_value[xdebug.mode] = debug
",
        preamble(&dirs)
    );
    assert_eq!(render_fpm_conf(&cfg), want);
}

#[test]
fn dev_defaults_config_path_is_under_the_config_dir() {
    let dirs = dirs();
    let cfg = PoolConfig::dev_defaults(
        PhpVersion::new(8, 3),
        Listen::UnixSocket(PathBuf::from("/kaarrot/run/fpm-8.3-1234.sock")),
        &dirs,
        1234,
    );
    assert_eq!(cfg.config_path, dirs.config.join("php-fpm-8.3-1234.conf"));
    assert_eq!(cfg.pid_file, dirs.state.join("fpm-8.3-1234.pid"));
    assert_eq!(cfg.error_log, dirs.state.join("fpm-8.3-1234.log"));
}
