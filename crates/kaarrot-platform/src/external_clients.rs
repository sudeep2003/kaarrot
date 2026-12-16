use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, Result};

use kaarrot_core::DbEngine;
pub use kaarrot_core::ExternalClientStatus;

struct Client {
    id: &'static str,
    display: &'static str,
    exe: &'static str,
    dirs: &'static [&'static str],
    uninstall_name: &'static str,
}

const CLIENTS: &[Client] = &[
    Client {
        id: "dbeaver",
        display: "DBeaver",
        exe: "dbeaver.exe",
        dirs: &["DBeaver", "DBeaver Community"],
        uninstall_name: "DBeaver",
    },
    Client {
        id: "heidisql",
        display: "HeidiSQL",
        exe: "heidisql.exe",
        dirs: &["HeidiSQL"],
        uninstall_name: "HeidiSQL",
    },
    Client {
        id: "tableplus",
        display: "TablePlus",
        exe: "TablePlus.exe",
        dirs: &["TablePlus"],
        uninstall_name: "TablePlus",
    },
];

fn find_client(name: &str) -> Result<&'static Client> {
    CLIENTS
        .iter()
        .find(|c| c.id == name)
        .ok_or_else(|| anyhow!("Unknown external client: {name}"))
}

fn status(client: &Client, uninstall: &[UninstallEntry]) -> ExternalClientStatus {
    let path = detect_client_path(client, uninstall);
    ExternalClientStatus {
        name: client.id.into(),
        display_name: client.display.into(),
        installed: path.is_some(),
        install_path: path.map(|p| p.display().to_string()),
    }
}

pub fn list_clients() -> Vec<ExternalClientStatus> {
    let uninstall = registry::uninstall_entries();
    CLIENTS.iter().map(|c| status(c, &uninstall)).collect()
}

pub fn detect_client(name: &str) -> Result<ExternalClientStatus> {
    let client = find_client(name)?;
    Ok(status(client, &registry::uninstall_entries()))
}

pub fn launch_client(name: &str, engine: DbEngine, port: u16) -> Result<()> {
    let client = find_client(name)?;
    let exe = detect_client_path(client, &registry::uninstall_entries()).ok_or_else(|| {
        anyhow!("{} is not installed — use Get it from the Database screen", client.display)
    })?;
    launch_command(&exe, client.id, engine, port)
        .spawn()
        .map(drop)
        .map_err(|e| anyhow!("Failed to launch {}: {e}", exe.display()))
}

fn launch_command(exe: &Path, client_id: &str, engine: DbEngine, port: u16) -> Command {
    let mut command = Command::new(exe);
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    for arg in connection_args(client_id, engine, port) {
        match arg {
            LaunchArg::Plain(value) => {
                command.arg(value);
            }
            LaunchArg::Quoted(value) => push_quoted(&mut command, &value),
        }
    }
    command
}

#[cfg(target_os = "windows")]
fn push_quoted(command: &mut Command, value: &str) {
    use std::os::windows::process::CommandExt;
    command.raw_arg(format!("\"{value}\""));
}

#[cfg(not(target_os = "windows"))]
fn push_quoted(command: &mut Command, value: &str) {
    command.arg(value);
}

const SERVER_HOST: &str = "127.0.0.1";

const fn server_user(engine: DbEngine) -> &'static str {
    match engine {
        DbEngine::Mysql | DbEngine::Mariadb => "root",
        DbEngine::Postgres => "postgres",
    }
}

fn connection_name(engine: DbEngine) -> String {
    format!("Kaarrot {}", engine.label())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LaunchArg {
    Plain(String),
    Quoted(String),
}

fn plain(value: impl Into<String>) -> LaunchArg {
    LaunchArg::Plain(value.into())
}

fn connection_args(client_id: &str, engine: DbEngine, port: u16) -> Vec<LaunchArg> {
    match client_id {
        "heidisql" => heidisql_args(engine, port),
        "dbeaver" => dbeaver_args(engine, port),
        "tableplus" => tableplus_args(engine, port),
        _ => Vec::new(),
    }
}

fn heidisql_args(engine: DbEngine, port: u16) -> Vec<LaunchArg> {
    let nettype = match engine {
        DbEngine::Mysql | DbEngine::Mariadb => "0",
        DbEngine::Postgres => "8",
    };
    vec![
        plain("-n"),
        plain(nettype),
        plain("-h"),
        LaunchArg::Quoted(SERVER_HOST.into()),
        plain("-P"),
        plain(port.to_string()),
        plain("-u"),
        plain(server_user(engine)),
    ]
}

fn dbeaver_args(engine: DbEngine, port: u16) -> Vec<LaunchArg> {
    let driver = match engine {
        DbEngine::Mysql => "mysql8",
        DbEngine::Mariadb => "mariaDB",
        DbEngine::Postgres => "postgres-jdbc",
    };
    let mut spec = vec![
        format!("driver={driver}"),
        format!("host={SERVER_HOST}"),
        format!("port={port}"),
        format!("user={}", server_user(engine)),
    ];
    if engine == DbEngine::Postgres {
        spec.push("database=postgres".into());
    }
    spec.push(format!("name={}", connection_name(engine)));
    spec.push("connect=true".into());
    vec![plain("-con"), plain(spec.join("|"))]
}

fn tableplus_args(engine: DbEngine, port: u16) -> Vec<LaunchArg> {
    let user = server_user(engine);
    let name = connection_name(engine).replace(' ', "%20");
    let url = match engine {
        DbEngine::Mysql | DbEngine::Mariadb => {
            format!("mysql://{user}@{SERVER_HOST}:{port}?name={name}")
        }
        DbEngine::Postgres => {
            format!("postgresql://{user}@{SERVER_HOST}:{port}/postgres?name={name}")
        }
    };
    vec![plain(url)]
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct UninstallEntry {
    display_name: String,
    install_location: Option<String>,
    display_icon: Option<String>,
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn detect_client_path(client: &Client, uninstall: &[UninstallEntry]) -> Option<PathBuf> {
    let mut candidates = app_path_candidates(client, &registry::app_paths(client.exe), env_var);
    candidates.extend(uninstall_candidates(client, uninstall, env_var));
    candidates.extend(fixed_candidates(client, env_var));
    candidates.into_iter().find(|p| p.is_file())
}

fn fixed_candidates(client: &Client, env: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = env(var).filter(|v| !v.trim().is_empty()) {
            roots.push(PathBuf::from(root));
        }
    }
    if let Some(local) = env("LOCALAPPDATA").filter(|v| !v.trim().is_empty()) {
        let local = PathBuf::from(local);
        roots.push(local.join("Programs"));
        roots.push(local);
    }
    roots
        .iter()
        .flat_map(|root| client.dirs.iter().map(move |dir| root.join(dir).join(client.exe)))
        .collect()
}

fn app_path_candidates(
    client: &Client,
    registered: &[String],
    env: impl Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    registered
        .iter()
        .map(|raw| PathBuf::from(unquote(&expand_env(raw, &env))))
        .filter(|p| p.is_absolute() && names_exe(p, client.exe))
        .collect()
}

fn uninstall_candidates(
    client: &Client,
    entries: &[UninstallEntry],
    env: impl Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in entries.iter().filter(|e| starts_with_ci(e.display_name.trim(), client.uninstall_name)) {
        if let Some(location) = entry.install_location.as_deref() {
            let dir = PathBuf::from(unquote(&expand_env(location, &env)));
            if dir.is_absolute() {
                out.push(dir.join(client.exe));
            }
        }
        if let Some(icon) = entry.display_icon.as_deref() {
            let path = PathBuf::from(icon_path(&expand_env(icon, &env)));
            if path.is_absolute() && names_exe(&path, client.exe) {
                out.push(path);
            }
        }
    }
    out
}

fn icon_path(raw: &str) -> String {
    let raw = raw.trim();
    let without_index = match raw.rsplit_once(',') {
        Some((path, index)) if index.trim().trim_start_matches('-').chars().all(|c| c.is_ascii_digit()) => path,
        _ => raw,
    };
    unquote(without_index)
}

fn unquote(raw: &str) -> String {
    raw.trim().trim_matches('"').trim().to_owned()
}

fn names_exe(path: &Path, exe: &str) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(exe))
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn expand_env(raw: &str, env: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        let (before, from_percent) = rest.split_at(start);
        out.push_str(before);
        let after = from_percent.get(1..).unwrap_or_default();
        match after.find('%') {
            Some(end) => {
                let name = after.get(..end).unwrap_or_default();
                match env(name).filter(|_| !name.is_empty()) {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = after.get(end + 1..).unwrap_or_default();
            }
            None => {
                out.push_str(from_percent);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(target_os = "windows")]
mod registry {
    use winreg::enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    };
    use winreg::RegKey;

    use super::UninstallEntry;

    const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

    fn views() -> [(RegKey, u32); 3] {
        [
            (RegKey::predef(HKEY_LOCAL_MACHINE), KEY_READ | KEY_WOW64_64KEY),
            (RegKey::predef(HKEY_LOCAL_MACHINE), KEY_READ | KEY_WOW64_32KEY),
            (RegKey::predef(HKEY_CURRENT_USER), KEY_READ),
        ]
    }

    pub(super) fn app_paths(exe: &str) -> Vec<String> {
        let key = format!(r"{APP_PATHS}\{exe}");
        views()
            .into_iter()
            .filter_map(|(root, access)| root.open_subkey_with_flags(&key, access).ok())
            .filter_map(|k| k.get_value::<String, _>("").ok())
            .collect()
    }

    pub(super) fn uninstall_entries() -> Vec<UninstallEntry> {
        let mut out = Vec::new();
        for (root, access) in views() {
            let Ok(list) = root.open_subkey_with_flags(UNINSTALL, access) else {
                continue;
            };
            for name in list.enum_keys().filter_map(Result::ok) {
                let Ok(key) = list.open_subkey_with_flags(&name, access) else {
                    continue;
                };
                let Ok(display_name) = key.get_value::<String, _>("DisplayName") else {
                    continue;
                };
                out.push(UninstallEntry {
                    display_name,
                    install_location: key.get_value("InstallLocation").ok(),
                    display_icon: key.get_value("DisplayIcon").ok(),
                });
            }
        }
        out
    }
}

#[cfg(not(target_os = "windows"))]
mod registry {
    use super::UninstallEntry;

    pub(super) fn app_paths(_exe: &str) -> Vec<String> {
        Vec::new()
    }

    pub(super) fn uninstall_entries() -> Vec<UninstallEntry> {
        Vec::new()
    }
}

pub fn vendor_url(name: &str) -> Option<&'static str> {
    match name {
        "dbeaver" => Some("https://dbeaver.io/download/"),
        "heidisql" => Some("https://www.heidisql.com/download.php"),
        "tableplus" => Some("https://tableplus.com/download"),
        _ => None,
    }
}

pub fn open_vendor_page(name: &str) -> Result<()> {
    let url = vendor_url(name).ok_or_else(|| anyhow!("No vendor URL for {name}"))?;
    open_url(url)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    Web(String),
    Folder(PathBuf),
}

pub fn classify_open_target(raw: &str) -> Result<OpenTarget> {
    if is_web_address(raw) {
        return Ok(OpenTarget::Web(raw.to_owned()));
    }
    let path = Path::new(raw);
    if path.is_absolute() && path.is_dir() {
        return Ok(OpenTarget::Folder(path.to_path_buf()));
    }
    Err(anyhow!(
        "Kaarrot only opens web addresses (http:// or https://) and existing folders — refused `{raw}`"
    ))
}

fn is_web_address(raw: &str) -> bool {
    let rest = strip_prefix_ascii_ci(raw, "https://").or_else(|| strip_prefix_ascii_ci(raw, "http://"));
    let Some(rest) = rest else {
        return false;
    };
    let has_host = rest.chars().next().is_some_and(|c| c != '/');
    has_host
        && raw.chars().all(|c| {
            c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}')
        })
}

fn strip_prefix_ascii_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

pub fn open_url(raw: &str) -> Result<()> {
    let target = classify_open_target(raw)?;
    launch(&target)
}

#[cfg(target_os = "windows")]
fn launch(target: &OpenTarget) -> Result<()> {
    open_command(target)
        .spawn()
        .map(drop)
        .map_err(|e| anyhow!("Failed to open {}: {e}", describe(target)))
}

#[cfg(target_os = "windows")]
fn open_command(target: &OpenTarget) -> Command {
    use crate::system_tools::powershell_with_target;
    match target {
        OpenTarget::Web(url) => powershell_with_target(
            "Start-Process -FilePath $env:KAARROT_SHELL_TARGET",
            std::ffi::OsStr::new(url),
        ),
        OpenTarget::Folder(dir) => powershell_with_target(
            "Invoke-Item -LiteralPath $env:KAARROT_SHELL_TARGET",
            dir.as_os_str(),
        ),
    }
}

#[cfg(not(target_os = "windows"))]
fn launch(target: &OpenTarget) -> Result<()> {
    let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let arg: &std::ffi::OsStr = match target {
        OpenTarget::Web(url) => std::ffi::OsStr::new(url),
        OpenTarget::Folder(dir) => dir.as_os_str(),
    };
    Command::new(program)
        .arg(arg)
        .spawn()
        .map(drop)
        .map_err(|e| anyhow!("Failed to open {}: {e}", describe(target)))
}

fn describe(target: &OpenTarget) -> String {
    match target {
        OpenTarget::Web(url) => url.clone(),
        OpenTarget::Folder(dir) => dir.display().to_string(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn client(id: &str) -> &'static Client {
        find_client(id).unwrap()
    }

    fn fake_env(name: &str) -> Option<String> {
        match name {
            "ProgramFiles" => Some(r"C:\Program Files".into()),
            "ProgramFiles(x86)" => Some(r"C:\Program Files (x86)".into()),
            "LOCALAPPDATA" => Some(r"C:\Users\dev\AppData\Local".into()),
            _ => None,
        }
    }

    fn texts(args: &[LaunchArg]) -> Vec<&str> {
        args.iter()
            .map(|a| match a {
                LaunchArg::Plain(s) | LaunchArg::Quoted(s) => s.as_str(),
            })
            .collect()
    }

    #[test]
    fn fixed_candidates_cover_both_program_files_and_the_per_user_folders() {
        let got = fixed_candidates(client("dbeaver"), fake_env);
        for want in [
            r"C:\Program Files\DBeaver\dbeaver.exe",
            r"C:\Program Files\DBeaver Community\dbeaver.exe",
            r"C:\Program Files (x86)\DBeaver\dbeaver.exe",
            r"C:\Users\dev\AppData\Local\Programs\DBeaver\dbeaver.exe",
            r"C:\Users\dev\AppData\Local\DBeaver\dbeaver.exe",
        ] {
            assert!(got.contains(&PathBuf::from(want)), "missing {want}: {got:?}");
        }
        assert!(fixed_candidates(client("heidisql"), fake_env)
            .contains(&PathBuf::from(r"C:\Program Files\HeidiSQL\heidisql.exe")));
        assert!(fixed_candidates(client("tableplus"), fake_env)
            .contains(&PathBuf::from(r"C:\Program Files\TablePlus\TablePlus.exe")));
    }

    #[test]
    fn a_missing_or_blank_root_adds_no_relative_candidates() {
        let env = |name: &str| (name == "ProgramFiles").then(|| "  ".to_owned());
        assert!(fixed_candidates(client("heidisql"), env).is_empty());
    }

    #[test]
    fn app_paths_are_unquoted_expanded_and_must_name_the_executable() {
        let registered = [
            r#""%LOCALAPPDATA%\DBeaver\dbeaver.exe""#.to_owned(),
            r"D:\Tools\dbeaver\DBEAVER.EXE".to_owned(),
            r"D:\Tools\other.exe".to_owned(),
            "dbeaver.exe".to_owned(),
        ];
        assert_eq!(
            app_path_candidates(client("dbeaver"), &registered, fake_env),
            vec![
                PathBuf::from(r"C:\Users\dev\AppData\Local\DBeaver\dbeaver.exe"),
                PathBuf::from(r"D:\Tools\dbeaver\DBEAVER.EXE"),
            ]
        );
    }

    #[test]
    fn uninstall_entries_match_by_display_name_and_use_location_and_icon() {
        let entries = [
            UninstallEntry {
                display_name: "HeidiSQL 12.10.0.7000".into(),
                install_location: Some(r"D:\Apps\HeidiSQL\".into()),
                display_icon: Some(r#""D:\Apps\HeidiSQL\heidisql.exe",0"#.into()),
            },
            UninstallEntry {
                display_name: "heidisql portable".into(),
                install_location: None,
                display_icon: Some(r"E:\heidi\heidisql.exe".into()),
            },
            UninstallEntry {
                display_name: "Some Other Tool".into(),
                install_location: Some(r"D:\Apps\HeidiSQL".into()),
                display_icon: None,
            },
            UninstallEntry {
                display_name: "HeidiSQL".into(),
                install_location: None,
                display_icon: Some(r"D:\Apps\HeidiSQL\unins000.exe".into()),
            },
            UninstallEntry {
                display_name: "HeidiSQL".into(),
                install_location: Some("HeidiSQL".into()),
                display_icon: None,
            },
        ];
        assert_eq!(
            uninstall_candidates(client("heidisql"), &entries, fake_env),
            vec![
                PathBuf::from(r"D:\Apps\HeidiSQL\heidisql.exe"),
                PathBuf::from(r"D:\Apps\HeidiSQL\heidisql.exe"),
                PathBuf::from(r"E:\heidi\heidisql.exe"),
            ]
        );
    }

    #[test]
    fn icon_references_lose_their_index_and_quotes() {
        assert_eq!(icon_path(r#""C:\x y\app.exe",0"#), r"C:\x y\app.exe");
        assert_eq!(icon_path(r"C:\x\app.exe,-101"), r"C:\x\app.exe");
        assert_eq!(icon_path(r"C:\x\app.exe"), r"C:\x\app.exe");
        assert_eq!(icon_path(r"C:\a,b\app.exe"), r"C:\a,b\app.exe");
    }

    #[test]
    fn env_references_expand_and_unknown_ones_stay() {
        assert_eq!(
            expand_env(r"%LOCALAPPDATA%\x\%NOPE%\%", fake_env),
            r"C:\Users\dev\AppData\Local\x\%NOPE%\%"
        );
        assert_eq!(expand_env("%%", fake_env), "%%");
        assert_eq!(expand_env("plain", fake_env), "plain");
    }

    #[test]
    fn detection_finds_a_per_user_install_and_ignores_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("Local");
        let exe = local.join("DBeaver").join("dbeaver.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        std::fs::create_dir_all(local.join("Programs").join("DBeaver").join("dbeaver.exe")).unwrap();
        let local_s = local.display().to_string();
        let env = move |name: &str| (name == "LOCALAPPDATA").then(|| local_s.clone());
        let found = fixed_candidates(client("dbeaver"), env).into_iter().find(|p| p.is_file());
        assert_eq!(found, Some(exe));
    }

    #[test]
    fn heidisql_connects_by_network_type_host_port_and_user() {
        assert_eq!(
            heidisql_args(DbEngine::Mysql, DbEngine::Mysql.default_port()),
            vec![
                plain("-n"),
                plain("0"),
                plain("-h"),
                LaunchArg::Quoted("127.0.0.1".into()),
                plain("-P"),
                plain("3306"),
                plain("-u"),
                plain("root"),
            ]
        );
        assert_eq!(
            texts(&heidisql_args(DbEngine::Mariadb, DbEngine::Mariadb.default_port())),
            ["-n", "0", "-h", "127.0.0.1", "-P", "3307", "-u", "root"]
        );
        assert_eq!(
            texts(&heidisql_args(DbEngine::Postgres, DbEngine::Postgres.default_port())),
            ["-n", "8", "-h", "127.0.0.1", "-P", "5432", "-u", "postgres"]
        );
        for engine in DbEngine::ALL {
            let args = texts(&heidisql_args(engine, engine.default_port())).join(" ");
            assert!(!args.contains("-d") && !args.contains("-p "), "{args}");
        }
    }

    #[test]
    fn dbeaver_gets_one_connection_spec() {
        assert_eq!(
            texts(&dbeaver_args(DbEngine::Mysql, DbEngine::Mysql.default_port())),
            ["-con", "driver=mysql8|host=127.0.0.1|port=3306|user=root|name=Kaarrot MySQL|connect=true"]
        );
        assert_eq!(
            texts(&dbeaver_args(DbEngine::Mariadb, DbEngine::Mariadb.default_port())),
            ["-con", "driver=mariaDB|host=127.0.0.1|port=3307|user=root|name=Kaarrot MariaDB|connect=true"]
        );
        assert_eq!(
            texts(&dbeaver_args(DbEngine::Postgres, DbEngine::Postgres.default_port())),
            [
                "-con",
                "driver=postgres-jdbc|host=127.0.0.1|port=5432|user=postgres|database=postgres|name=Kaarrot PostgreSQL|connect=true"
            ]
        );
    }

    #[test]
    fn tableplus_gets_a_connection_url() {
        assert_eq!(
            texts(&tableplus_args(DbEngine::Mysql, DbEngine::Mysql.default_port())),
            ["mysql://root@127.0.0.1:3306?name=Kaarrot%20MySQL"]
        );
        assert_eq!(
            texts(&tableplus_args(DbEngine::Mariadb, DbEngine::Mariadb.default_port())),
            ["mysql://root@127.0.0.1:3307?name=Kaarrot%20MariaDB"]
        );
        assert_eq!(
            texts(&tableplus_args(DbEngine::Postgres, DbEngine::Postgres.default_port())),
            ["postgresql://postgres@127.0.0.1:5432/postgres?name=Kaarrot%20PostgreSQL"]
        );
    }

    #[test]
    fn every_client_takes_a_preset_for_every_engine() {
        for c in CLIENTS {
            for engine in DbEngine::ALL {
                assert!(!connection_args(c.id, engine, engine.default_port()).is_empty(), "{} / {engine:?}", c.id);
            }
        }
        assert!(connection_args("nope", DbEngine::Mysql, 3306).is_empty());
    }

    #[test]
    fn every_client_connects_to_the_port_it_is_given() {
        for c in CLIENTS {
            let args = texts(&connection_args(c.id, DbEngine::Postgres, 5433)).join(" ");
            assert!(args.contains("5433"), "{}: {args}", c.id);
            assert!(!args.contains("5432"), "{}: {args}", c.id);
        }
    }

    #[test]
    fn listing_reports_every_client_once() {
        let rows = list_clients();
        let ids: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(ids, ["dbeaver", "heidisql", "tableplus"]);
        for row in rows {
            assert_eq!(row.installed, row.install_path.is_some());
            if let Some(path) = row.install_path {
                assert!(Path::new(&path).is_file(), "{path}");
            }
        }
    }

    #[test]
    fn launching_an_unknown_client_is_refused() {
        assert!(launch_client("nope", DbEngine::Mysql, 3306).is_err());
        assert!(detect_client("nope").is_err());
    }

    #[test]
    fn the_launch_runs_the_client_itself_with_separate_arguments() {
        let exe = PathBuf::from(r"C:\Program Files\DBeaver\dbeaver.exe");
        let command = launch_command(&exe, "dbeaver", DbEngine::Postgres, 5432);
        assert_eq!(Path::new(command.get_program()), exe);
        assert_eq!(command.get_current_dir(), exe.parent());
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args.len(), 2);
        assert_eq!(args.first().copied(), Some(std::ffi::OsStr::new("-con")));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn the_quoted_host_reaches_the_command_line_in_quotes() {
        let command = launch_command(Path::new(r"C:\h\heidisql.exe"), "heidisql", DbEngine::Mysql, 3306);
        let args: Vec<_> = command.get_args().filter_map(|a| a.to_str()).collect();
        assert_eq!(args, ["-n", "0", "-h", "\"127.0.0.1\"", "-P", "3306", "-u", "root"]);
    }

    #[test]
    fn every_address_kaarrot_builds_is_accepted() {
        for url in [
            "http://shop.test",
            "https://shop.test",
            "https://shop.test:8443/",
            "http://localhost/phpmyadmin",
            "https://blog.test/wp-admin/?kaarrot_login_token=0123456789abcdef",
            "https://dbeaver.io/download/",
            "https://www.heidisql.com/download.php",
            "HTTP://SHOP.TEST",
        ] {
            assert_eq!(classify_open_target(url).unwrap(), OpenTarget::Web(url.to_owned()), "{url}");
        }
    }

    #[test]
    fn anything_that_is_not_a_web_address_or_a_folder_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("tool.exe");
        std::fs::write(&file, b"").unwrap();
        let file = file.display().to_string();
        for raw in [
            "",
            "shop.test",
            "x&echo.KAARROT_INJECTED",
            r"C:\kaarrot-no-such-dir&calc",
            "relative-folder",
            file.as_str(),
            "vscode://file/C:/x",
            "javascript:alert(1)",
            "file:///C:/Windows",
            "ms-settings:",
            "http://",
            "http:///etc/passwd",
            "http://a b",
            "https://x/\"--new-window",
            "http://x/<y>",
            "http://x/\ny",
            "http://x/^calc",
            "http://x|calc",
        ] {
            assert!(classify_open_target(raw).is_err(), "accepted {raw:?}");
        }
    }

    #[test]
    fn a_folder_whose_name_holds_shell_symbols_is_still_just_a_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("shop&calc");
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.display().to_string();
        assert_eq!(classify_open_target(&raw).unwrap(), OpenTarget::Folder(dir));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn the_launch_carries_the_target_only_in_the_environment() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("shop&calc");
        let targets = [
            (OpenTarget::Folder(dir.clone()), "Invoke-Item -LiteralPath $env:KAARROT_SHELL_TARGET", dir.into_os_string()),
            (
                OpenTarget::Web("https://shop.test".to_owned()),
                "Start-Process -FilePath $env:KAARROT_SHELL_TARGET",
                std::ffi::OsString::from("https://shop.test"),
            ),
        ];
        for (target, script, value) in targets {
            let command = open_command(&target);
            let program = std::path::Path::new(command.get_program()).to_path_buf();
            assert!(program.is_absolute(), "PowerShell was not resolved absolutely: {program:?}");
            assert_ne!(
                program.file_name().and_then(std::ffi::OsStr::to_str).map(str::to_ascii_lowercase),
                Some("cmd.exe".to_owned())
            );
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(args.last().copied(), Some(std::ffi::OsStr::new(script)));
            assert!(!args.contains(&value.as_os_str()), "target on the command line: {args:?}");
            assert!(command
                .get_envs()
                .any(|(k, v)| k == std::ffi::OsStr::new("KAARROT_SHELL_TARGET") && v == Some(value.as_os_str())));
        }
    }
}
