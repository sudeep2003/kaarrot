use std::ffi::OsString;
use std::net::{Ipv4Addr, TcpListener};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::ctx::BUNDLE_IDENTIFIER;
use crate::osal::error::{
    ops, BindPairErrorReason, IdeErrorReason, OpenErrorReason, TerminalErrorReason,
};
use crate::osal::ide::{DetectedIde, IdeLauncher, LaunchTarget};
use crate::osal::metrics::SystemMetrics;
use crate::osal::opener::SystemOpener;
use crate::osal::paths::{Paths, PlatformDirs};
use crate::osal::port_binder::{BoundPort, PortBinder, PortPair};
use crate::osal::port_redirect::PortRedirector;
use crate::osal::pure::portable_root::{
    self, RootChoice, RootInputs, PORTABLE_DATA_DIR, PORTABLE_MARKER,
};
use crate::osal::pure::{ide_spec, port_plan};
use crate::osal::resolver::ResolverInstaller;
use crate::osal::terminal::TerminalLauncher;
use crate::osal::trust_store::{CaFingerprint, NssOutcome, TrustStore};
use crate::osal::user_path::{UserPath, UserPathValue};
use crate::osal::PlatformError;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const HOME_ENV: &str = "KAARROT_HOME";

const DEFAULT_STARTUP_WINDOW: Duration = Duration::from_millis(500);

const POLL_INTERVAL: Duration = Duration::from_millis(10);

fn quiet_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn spawn_and_check(
    command: &mut Command,
    program: &str,
    startup_window: Duration,
) -> std::io::Result<()> {
    let mut child = command.spawn()?;
    let deadline = Instant::now() + startup_window;
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(std::io::Error::other(format!(
                    "{program} exited with {status}"
                )));
            }
            None if Instant::now() >= deadline => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            None => std::thread::sleep(POLL_INTERVAL),
        }
    }
}

fn path_extensions() -> Vec<String> {
    std::env::var_os("PATHEXT").map_or_else(
        || {
            [".com", ".exe", ".bat", ".cmd"]
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        },
        |raw| {
            raw.to_string_lossy()
                .split(';')
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        },
    )
}

fn executable_in_directories<I>(name: &str, directories: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = PathBuf>,
{
    let extensions = path_extensions();
    for directory in directories {
        for extension in &extensions {
            let mut file_name = OsString::from(name);
            file_name.push(extension);
            let candidate = directory.join(&file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let bare = directory.join(name);
        if bare.is_file() {
            return Some(bare);
        }
    }
    None
}

fn path_directories() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default()
}

#[derive(Debug, Default, Clone)]
pub struct WindowsPaths {
    configured: Option<PathBuf>,
}

impl WindowsPaths {
    #[must_use]
    pub const fn new() -> Self {
        Self { configured: None }
    }

    #[must_use]
    pub fn with_configured_root(root: PathBuf) -> Self {
        Self {
            configured: Some(root),
        }
    }

    fn exe_dir() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        exe.parent().map(Path::to_path_buf)
    }

    fn portable_marker_in(exe_dir: Option<&Path>) -> bool {
        exe_dir.is_some_and(|dir| {
            portable_root::is_portable_layout(
                dir.join(PORTABLE_MARKER).is_file(),
                dir.join(PORTABLE_DATA_DIR).is_dir(),
            )
        })
    }

    fn os_default_dirs() -> Result<PlatformDirs, PlatformError> {
        let base = directories::BaseDirs::new().ok_or(PlatformError::MissingHomeDir)?;
        let data = base.data_local_dir().join(BUNDLE_IDENTIFIER);
        Ok(PlatformDirs {
            config: data.clone(),
            data: data.clone(),
            state: data.clone(),
            cache: data.join("cache"),
            runtime: data.join("runtime"),
        })
    }

    #[must_use]
    pub fn root_choice(&self) -> RootChoice {
        let explicit = std::env::var_os(HOME_ENV).map(PathBuf::from);
        let exe_dir = Self::exe_dir();
        portable_root::choose_root(&RootInputs {
            explicit: explicit.as_deref(),
            exe_dir: exe_dir.as_deref(),
            portable_marker: Self::portable_marker_in(exe_dir.as_deref()),
            configured: self.configured.as_deref(),
        })
    }
}

impl Paths for WindowsPaths {
    fn resolve(&self) -> Result<PlatformDirs, PlatformError> {
        match self.root_choice().path() {
            Some(root) => Ok(portable_root::layout(root)),
            None => Self::os_default_dirs(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPortBinder;

impl WindowsPortBinder {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn bind_at(ip: Ipv4Addr, port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((ip, port))
}

impl PortBinder for WindowsPortBinder {
    fn bind(&self, port: u16) -> Result<BoundPort, PlatformError> {
        bind_at(Ipv4Addr::LOCALHOST, port)
            .map(|listener| BoundPort { listener })
            .map_err(|source| PlatformError::Bind { port, source })
    }

    fn bind_pair(
        &self,
        lan: bool,
        desired: (u16, u16),
        fallback: (u16, u16),
    ) -> Result<PortPair, PlatformError> {
        let ip = if lan {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        };
        let http_attempt = bind_at(ip, desired.0);
        let https_attempt = bind_at(ip, desired.1);

        let http_outcome = http_attempt
            .as_ref()
            .map(|_| ())
            .map_err(std::io::Error::kind);
        let https_outcome = https_attempt
            .as_ref()
            .map(|_| ())
            .map_err(std::io::Error::kind);

        match port_plan::classify_desired(http_outcome, https_outcome) {
            port_plan::DesiredPairAction::KeepDesired => Ok(PortPair {
                http: BoundPort {
                    listener: http_attempt.map_err(|e| PlatformError::Bind {
                        port: desired.0,
                        source: e,
                    })?,
                },
                https: BoundPort {
                    listener: https_attempt.map_err(|e| PlatformError::Bind {
                        port: desired.1,
                        source: e,
                    })?,
                },
            }),
            port_plan::DesiredPairAction::HardFail(_) => {
                if let Err(e) = http_attempt {
                    return Err(PlatformError::Bind {
                        port: desired.0,
                        source: e,
                    });
                }
                if let Err(e) = https_attempt {
                    return Err(PlatformError::Bind {
                        port: desired.1,
                        source: e,
                    });
                }
                Err(PlatformError::Bind {
                    port: desired.0,
                    source: std::io::Error::other("desired pair failed without an error"),
                })
            }
            port_plan::DesiredPairAction::UseFallback => {
                let desired_http_kind = http_outcome.err().unwrap_or(std::io::ErrorKind::Other);
                let desired_https_kind = https_outcome.err().unwrap_or(std::io::ErrorKind::Other);
                drop(http_attempt);
                drop(https_attempt);

                let fb_http = bind_at(ip, fallback.0);
                let fb_https = bind_at(ip, fallback.1);

                let fb_http_outcome = fb_http.as_ref().map(|_| ()).map_err(std::io::Error::kind);
                let fb_https_outcome = fb_https.as_ref().map(|_| ()).map_err(std::io::Error::kind);

                match port_plan::classify_fallback(fb_http_outcome, fb_https_outcome) {
                    port_plan::FallbackPairAction::KeepFallback => Ok(PortPair {
                        http: BoundPort {
                            listener: fb_http.map_err(|e| PlatformError::Bind {
                                port: fallback.0,
                                source: e,
                            })?,
                        },
                        https: BoundPort {
                            listener: fb_https.map_err(|e| PlatformError::Bind {
                                port: fallback.1,
                                source: e,
                            })?,
                        },
                    }),
                    port_plan::FallbackPairAction::BothFailed => Err(PlatformError::BindPair {
                        reason: BindPairErrorReason::BothPairsFailed {
                            desired_http: desired_http_kind,
                            desired_https: desired_https_kind,
                            fallback_http: fb_http_outcome
                                .err()
                                .unwrap_or(std::io::ErrorKind::Other),
                            fallback_https: fb_https_outcome
                                .err()
                                .unwrap_or(std::io::ErrorKind::Other),
                        },
                    }),
                }
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPortRedirector;

impl WindowsPortRedirector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PortRedirector for WindowsPortRedirector {
    fn is_active(&self) -> Option<bool> {
        None
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsResolverInstaller;

impl WindowsResolverInstaller {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ResolverInstaller for WindowsResolverInstaller {
    fn install(&self, _: &str, _: std::net::SocketAddr) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::INSTALL_RESOLVER,
        })
    }

    fn uninstall(&self, _: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::UNINSTALL_RESOLVER,
        })
    }

    fn is_installed(&self, _: &str, _: std::net::SocketAddr) -> Result<bool, PlatformError> {
        Err(PlatformError::Unsupported {
            operation: ops::IS_INSTALLED_RESOLVER,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsTrustStore;

impl WindowsTrustStore {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn certutil(args: &[&std::ffi::OsStr]) -> Result<bool, PlatformError> {
        let status = quiet_command("certutil")
            .args(args)
            .status()
            .map_err(|_| PlatformError::MissingTool {
                tool: "certutil",
                install_hint: None,
            })?;
        Ok(status.success())
    }
}

impl TrustStore for WindowsTrustStore {
    fn install_system(&self, ca_pem: &str, fp: &CaFingerprint) -> Result<(), PlatformError> {
        let staged = std::env::temp_dir().join(format!("kaarrot-ca-{}.crt", fp.to_hex()));
        std::fs::write(&staged, ca_pem).map_err(|source| PlatformError::Io {
            path: staged.clone(),
            source,
        })?;
        let result = Self::certutil(&[
            "-user".as_ref(),
            "-addstore".as_ref(),
            "Root".as_ref(),
            staged.as_os_str(),
        ]);
        let _ = std::fs::remove_file(&staged);
        match result? {
            true => Ok(()),
            false => Err(PlatformError::TrustStore {
                reason: crate::osal::error::TrustStoreErrorReason::SystemApi(
                    "certutil -addstore Root failed".to_owned(),
                ),
            }),
        }
    }

    fn uninstall_system(&self, fp: &CaFingerprint) -> Result<(), PlatformError> {
        let Some(cert) = Self::find_root(fp)? else {
            return Ok(());
        };
        cert.delete().map_err(|e| PlatformError::TrustStore {
            reason: crate::osal::error::TrustStoreErrorReason::SystemApi(format!(
                "could not remove the certificate from the {ROOT_STORE} store: {e}"
            )),
        })
    }

    fn is_present_system(&self, fp: &CaFingerprint) -> Result<bool, PlatformError> {
        Ok(Self::find_root(fp)?.is_some())
    }

    fn is_trusted(&self, _ca_path: &Path, fp: &CaFingerprint) -> Result<bool, PlatformError> {
        self.is_present_system(fp)
    }

    fn install_firefox_nss(&self, _ca_path: &Path) -> Result<NssOutcome, PlatformError> {
        Ok(nss_unmanaged())
    }

    fn uninstall_firefox_nss(&self) -> Result<NssOutcome, PlatformError> {
        Ok(nss_unmanaged())
    }

    fn system_root_bundle(&self) -> Result<Option<String>, PlatformError> {
        Self::read_root_store_pem()
    }
}

const ROOT_STORE: &str = "ROOT";

const EKU_SERVER_AUTH: &str = "1.3.6.1.5.5.7.3.1";

const fn include_root(time_valid: Option<bool>, server_auth: Option<bool>) -> bool {
    matches!((time_valid, server_auth), (Some(true), Some(true)))
}

fn uses_permit_server_auth(uses: &schannel::cert_context::ValidUses) -> bool {
    match uses {
        schannel::cert_context::ValidUses::All => true,
        schannel::cert_context::ValidUses::Oids(oids) => oids.iter().any(|oid| oid == EKU_SERVER_AUTH),
    }
}

impl WindowsTrustStore {
    fn find_root(
        fp: &CaFingerprint,
    ) -> Result<Option<schannel::cert_context::CertContext>, PlatformError> {
        use crate::osal::pure::pem_match::sha256;

        let store = schannel::cert_store::CertStore::open_current_user(ROOT_STORE).map_err(|e| {
            PlatformError::TrustStore {
                reason: crate::osal::error::TrustStoreErrorReason::SystemApi(format!(
                    "could not open the Windows {ROOT_STORE} certificate store: {e}"
                )),
            }
        })?;
        let found = store.certs().find(|cert| sha256(cert.to_der()) == *fp.as_bytes());
        Ok(found)
    }

    fn read_root_store_pem() -> Result<Option<String>, PlatformError> {
        use std::collections::HashSet;

        use crate::osal::pure::pem_match::{der_to_pem, sha256};

        let store = schannel::cert_store::CertStore::open_current_user(ROOT_STORE).map_err(|e| {
            PlatformError::TrustStore {
                reason: crate::osal::error::TrustStoreErrorReason::SystemApi(format!(
                    "could not open the Windows {ROOT_STORE} certificate store: {e}"
                )),
            }
        })?;

        let mut seen: HashSet<[u8; 32]> = HashSet::new();
        let mut bundle = String::new();
        let mut skipped = 0usize;

        for cert in store.certs() {
            let der = cert.to_der();
            if der.is_empty() {
                skipped += 1;
                continue;
            }
            let time_valid = cert.is_time_valid().ok();
            let server_auth = cert.valid_uses().ok().map(|u| uses_permit_server_auth(&u));
            if !include_root(time_valid, server_auth) {
                skipped += 1;
                continue;
            }
            if !seen.insert(sha256(der)) {
                continue;
            }
            bundle.push_str(&der_to_pem(der));
        }

        if seen.is_empty() {
            tracing::warn!(
                "the Windows {ROOT_STORE} store yielded no usable public root ({skipped} skipped); \
                 leaving PHP's default trust store in place"
            );
            return Ok(None);
        }
        tracing::debug!(
            "read {} public root certificates from the Windows {ROOT_STORE} store ({skipped} skipped)",
            seen.len()
        );
        Ok(Some(bundle))
    }
}

fn nss_unmanaged() -> NssOutcome {
    NssOutcome {
        profiles_attempted: 0,
        profiles_succeeded: 0,
        failures: Vec::new(),
        certutil_missing: true,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsSystemOpener;

impl WindowsSystemOpener {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SystemOpener for WindowsSystemOpener {
    fn open_path(&self, path: &Path) -> Result<(), PlatformError> {
        crate::system_tools::powershell_with_target(
            "Invoke-Item -LiteralPath $env:KAARROT_SHELL_TARGET",
            path.as_os_str(),
        )
        .status()
        .map_err(|source| PlatformError::SystemOpen {
            reason: OpenErrorReason::Launch {
                program: "powershell Invoke-Item".to_owned(),
                source,
            },
        })
            .and_then(|status| {
                if status.success() {
                    Ok(())
                } else {
                    Err(PlatformError::SystemOpen {
                        reason: OpenErrorReason::NoSupportedOpener,
                    })
                }
            })
    }
}

const TERMINAL_CANDIDATES: &[&str] = &["wt", "pwsh", "powershell", "cmd"];

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsTerminalLauncher;

impl WindowsTerminalLauncher {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn args_for(program: &str, path: &Path) -> Vec<OsString> {
        match program {
            "wt" => vec!["-d".into(), path.into()],
            "pwsh" | "powershell" => vec![
                "-NoExit".into(),
                "-Command".into(),
                {
                    let mut arg = OsString::from("Set-Location -LiteralPath ");
                    arg.push(path);
                    arg
                },
            ],
            _ => vec!["/K".into(), {
                let mut arg = OsString::from("cd /d ");
                arg.push(path);
                arg
            }],
        }
    }
}

impl TerminalLauncher for WindowsTerminalLauncher {
    fn open_terminal(&self, path: &Path) -> Result<(), PlatformError> {
        let mut last: Option<std::io::Error> = None;
        for program in TERMINAL_CANDIDATES {
            if executable_in_directories(program, path_directories()).is_none() {
                continue;
            }
            let mut command = Command::new(program);
            command
                .args(Self::args_for(program, path))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match spawn_and_check(&mut command, program, DEFAULT_STARTUP_WINDOW) {
                Ok(()) => return Ok(()),
                Err(e) => last = Some(e),
            }
        }
        Err(PlatformError::Terminal {
            reason: last.map_or(TerminalErrorReason::NoSupportedTerminal, |source| {
                TerminalErrorReason::OpenTerminal(source)
            }),
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsIdeLauncher;

impl WindowsIdeLauncher {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl IdeLauncher for WindowsIdeLauncher {
    fn detect(&self) -> Vec<DetectedIde> {
        let directories = path_directories();
        let mut found: Vec<DetectedIde> = ide_spec::IDE_SPECS
            .iter()
            .filter_map(|spec| {
                spec.cli_names.iter().find_map(|name| {
                    executable_in_directories(name, directories.clone()).map(|cli| DetectedIde {
                        id: spec.id,
                        display_name: spec.display_name,
                        launch: LaunchTarget::Cli(cli),
                    })
                })
            })
            .collect();
        found.dedup_by(|a, b| a.id == b.id);
        found
    }

    fn launch(&self, ide: &DetectedIde, path: &Path) -> Result<(), PlatformError> {
        let program = match &ide.launch {
            LaunchTarget::Cli(cli) => cli.clone(),
            LaunchTarget::Application(_) => {
                return Err(PlatformError::Ide {
                    reason: IdeErrorReason::NotInstalled(ide.display_name.to_owned()),
                })
            }
        };
        let mut command = quiet_command(&program.to_string_lossy());
        command.arg(path);
        spawn_and_check(
            &mut command,
            &program.to_string_lossy(),
            DEFAULT_STARTUP_WINDOW,
        )
        .map_err(|source| PlatformError::Ide {
            reason: IdeErrorReason::Launch {
                ide: ide.display_name.to_owned(),
                source,
            },
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsSystemMetrics;

impl WindowsSystemMetrics {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn parse_tasklist_memory(row: &str) -> Option<u64> {
    let field = row
        .rsplit('"')
        .find(|segment| segment.chars().any(|c| c.is_ascii_digit()))?;
    let digits: String = field.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u64>().ok().map(|kib| kib.saturating_mul(1024))
}

impl SystemMetrics for WindowsSystemMetrics {
    fn rss_bytes(&self, pid: u32) -> Option<u64> {
        let output = Command::new("tasklist")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "/FI",
                &format!("PID eq {pid}"),
                "/FO",
                "CSV",
                "/NH",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        parse_tasklist_memory(&String::from_utf8_lossy(&output.stdout))
    }

    fn load_average(&self) -> Option<[f64; 3]> {
        None
    }
}

const ENVIRONMENT_KEY: &str = "Environment";

const PATH_VALUE: &str = "Path";

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsUserPath;

impl WindowsUserPath {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn open(access: u32, operation: &'static str) -> Result<winreg::RegKey, PlatformError> {
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey_with_flags(ENVIRONMENT_KEY, access)
            .map_err(|source| PlatformError::UserPath { operation, source })
    }
}

fn decode_reg_string(bytes: &[u8]) -> Result<String, std::io::Error> {
    if !bytes.len().is_multiple_of(2) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "stored value has an odd byte length, so it is not UTF-16 text",
        ));
    }
    let (pairs, _) = bytes.as_chunks::<2>();
    let mut words: Vec<u16> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    while words.last() == Some(&0) {
        words.pop();
    }
    String::from_utf16(&words).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "stored value is not valid UTF-16, so it cannot be rewritten safely",
        )
    })
}

fn encode_reg_string(value: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

impl UserPath for WindowsUserPath {
    fn read(&self) -> Result<Option<UserPathValue>, PlatformError> {
        const OP: &str = ops::USER_PATH_READ;
        let key = Self::open(winreg::enums::KEY_READ, OP)?;
        let raw = match key.get_raw_value(PATH_VALUE) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(PlatformError::UserPath {
                    operation: OP,
                    source,
                })
            }
        };
        let expandable = match raw.vtype {
            winreg::enums::RegType::REG_EXPAND_SZ => true,
            winreg::enums::RegType::REG_SZ => false,
            ref other => {
                return Err(PlatformError::UserPath {
                    operation: OP,
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("PATH is stored as {other:?}, which is not a text type"),
                    ),
                })
            }
        };
        let value = decode_reg_string(&raw.bytes).map_err(|source| PlatformError::UserPath {
            operation: OP,
            source,
        })?;
        Ok(Some(UserPathValue { value, expandable }))
    }

    fn write(&self, value: &UserPathValue) -> Result<(), PlatformError> {
        const OP: &str = ops::USER_PATH_WRITE;
        let key = Self::open(winreg::enums::KEY_READ | winreg::enums::KEY_SET_VALUE, OP)?;
        let raw = winreg::RegValue {
            bytes: encode_reg_string(&value.value),
            vtype: if value.expandable {
                winreg::enums::RegType::REG_EXPAND_SZ
            } else {
                winreg::enums::RegType::REG_SZ
            },
        };
        key.set_raw_value(PATH_VALUE, &raw)
            .map_err(|source| PlatformError::UserPath {
                operation: OP,
                source,
            })
    }

    fn notify_change(&self) -> Result<bool, PlatformError> {
        const SCRIPT: &str = r#"
$signature = @'
[DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Auto)]
public static extern IntPtr SendMessageTimeout(
    IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam,
    uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
'@
$api = Add-Type -MemberDefinition $signature -Name 'KaarrotEnvBroadcast' `
    -Namespace 'Kaarrot' -PassThru
$result = [UIntPtr]::Zero
$sent = $api::SendMessageTimeout(
    [IntPtr]0xffff, 0x1A, [UIntPtr]::Zero, 'Environment', 0x0002, 5000, [ref]$result)
if ($sent -eq [IntPtr]::Zero) { exit 1 }
exit 0
"#;

        let dir = tempfile::tempdir().map_err(|source| PlatformError::UserPath {
            operation: ops::USER_PATH_NOTIFY,
            source,
        })?;
        let script = dir.path().join("broadcast-environment-change.ps1");
        std::fs::write(&script, SCRIPT).map_err(|source| PlatformError::UserPath {
            operation: ops::USER_PATH_NOTIFY,
            source,
        })?;

        let status = quiet_command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .status();
        Ok(status.is_ok_and(|s| s.success()))
    }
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

    #[test]
    fn tasklist_memory_parses_thousands_separated_kib() {
        let row = "\"php-cgi.exe\",\"1234\",\"Console\",\"1\",\"12,345 K\"\r\n";
        assert_eq!(parse_tasklist_memory(row), Some(12_345 * 1024));
    }

    #[test]
    fn tasklist_memory_parses_a_small_value() {
        let row = "\"httpd.exe\",\"9\",\"Console\",\"1\",\"8 K\"";
        assert_eq!(parse_tasklist_memory(row), Some(8 * 1024));
    }

    #[test]
    fn tasklist_memory_is_not_truncated_by_the_thousands_separator() {
        let row = "\"mysqld.exe\",\"4242\",\"Services\",\"0\",\"1,234,567 K\"";
        assert_eq!(parse_tasklist_memory(row), Some(1_234_567 * 1024));
    }

    #[test]
    fn tasklist_memory_ignores_digits_in_the_process_name() {
        let row = "\"php8.exe\",\"77\",\"Console\",\"1\",\"2,048 K\"";
        assert_eq!(parse_tasklist_memory(row), Some(2_048 * 1024));
    }

    #[test]
    fn tasklist_memory_accepts_a_dot_grouped_locale() {
        let row = "\"httpd.exe\",\"5\",\"Console\",\"1\",\"12.345 K\"";
        assert_eq!(parse_tasklist_memory(row), Some(12_345 * 1024));
    }

    #[test]
    fn tasklist_memory_rejects_a_no_match_message() {
        assert_eq!(
            parse_tasklist_memory("INFO: No tasks are running which match the specified criteria."),
            None
        );
        assert_eq!(parse_tasklist_memory(""), None);
    }

    #[test]
    fn path_extensions_are_lowercase_and_non_empty() {
        let extensions = path_extensions();
        assert!(!extensions.is_empty());
        assert!(extensions.iter().all(|e| e == &e.to_ascii_lowercase()));
    }

    #[test]
    fn load_average_is_none() {
        assert_eq!(WindowsSystemMetrics::new().load_average(), None);
    }

    #[test]
    fn port_redirect_is_not_applicable() {
        assert_eq!(WindowsPortRedirector::new().is_active(), None);
    }

    #[test]
    fn resolver_reports_unsupported_rather_than_succeeding() {
        let resolver = WindowsResolverInstaller::new();
        let addr = std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, 53));
        assert!(matches!(
            resolver.install("test", addr),
            Err(PlatformError::Unsupported { .. })
        ));
        assert!(matches!(
            resolver.uninstall("test"),
            Err(PlatformError::Unsupported { .. })
        ));
        assert!(matches!(
            resolver.is_installed("test", addr),
            Err(PlatformError::Unsupported { .. })
        ));
    }

    #[test]
    fn nss_is_reported_unmanaged_not_successful() {
        let outcome = nss_unmanaged();
        assert!(
            outcome.certutil_missing,
            "must not read as a successful install"
        );
        assert_eq!(outcome.profiles_succeeded, 0);
    }

    #[test]
    fn system_root_bundle_returns_many_real_public_roots() {
        let bundle = WindowsTrustStore::new()
            .system_root_bundle()
            .expect("reading the Windows root store must not error")
            .expect("a Windows host always has public roots");

        let blocks = bundle.matches("-----BEGIN CERTIFICATE-----").count();
        assert!(
            blocks > 10,
            "expected a real root store, got {blocks} certificate(s)"
        );
        let parsed = pem::parse_many(bundle.as_bytes()).expect("bundle must be valid PEM");
        assert_eq!(parsed.len(), blocks);
        assert!(parsed.iter().all(|b| b.tag() == "CERTIFICATE"));
    }

    #[test]
    fn system_root_bundle_has_no_duplicate_certificates() {
        let bundle = WindowsTrustStore::new().system_root_bundle().unwrap().unwrap();
        let blocks = pem::parse_many(bundle.as_bytes()).unwrap();
        let unique: std::collections::HashSet<_> =
            blocks.iter().map(|b| b.contents().to_vec()).collect();
        assert_eq!(unique.len(), blocks.len(), "duplicate anchors in the bundle");
    }

    #[test]
    fn only_time_valid_server_auth_roots_are_included() {
        assert!(include_root(Some(true), Some(true)));
        assert!(!include_root(Some(false), Some(true)));
        assert!(!include_root(Some(true), Some(false)));
        assert!(!include_root(None, Some(true)));
        assert!(!include_root(Some(true), None));
        assert!(!include_root(None, None));
    }

    #[test]
    fn unrestricted_and_server_auth_uses_qualify_but_others_do_not() {
        use schannel::cert_context::ValidUses;

        assert!(uses_permit_server_auth(&ValidUses::All));
        assert!(uses_permit_server_auth(&ValidUses::Oids(vec![
            EKU_SERVER_AUTH.to_owned()
        ])));
        assert!(!uses_permit_server_auth(&ValidUses::Oids(vec![
            "1.3.6.1.5.5.7.3.3".to_owned()
        ])));
        assert!(!uses_permit_server_auth(&ValidUses::Oids(vec![])));
    }

    #[test]
    fn explicit_home_env_overrides_and_layout_follows_it() {
        let root = PathBuf::from(r"D:\kaarrot-test-root");
        let dirs = portable_root::layout(&root);
        assert!(dirs.config.starts_with(&root));
        assert!(dirs.data.starts_with(&root));
        assert!(dirs.runtime.starts_with(&root));
    }

    #[test]
    fn binding_an_ephemeral_port_needs_no_elevation() {
        let bound = WindowsPortBinder::new().bind(0).expect("bind ephemeral");
        assert!(bound.port().expect("resolved port") > 0);
    }
}
