#[cfg(not(unix))]
pub async fn run_elevate(
    _target: Option<crate::base::cli::ElevateTarget>,
    _undo: bool,
) -> std::process::ExitCode {
    eprintln!("kaarrot: elevate is only supported on Unix (macOS/Linux)");
    std::process::ExitCode::from(78)
}

#[cfg(unix)]
pub use unix_impl::run_elevate;

#[cfg(unix)]
pub(crate) use unix_impl::{is_root, sibling_binaries, spawn_helper, sudo_uid};

#[cfg(unix)]
mod unix_impl {
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};

    use kaarrot_ipc::base::{Request, Response};
    use kaarrot_platform::{CaFingerprint, HelperInvocation};

    use crate::base::cli::ElevateTarget;
    use crate::base::error::ClientError;
    use crate::base::transport;

    struct Facts {
        dns_addr: SocketAddr,
        dns_unbound: Option<u16>,
        dns_health_error: Option<String>,
        tld: String,
        ca_path: PathBuf,
        ca_fingerprint: String,
        #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
        http_port: u16,
        #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
        https_port: u16,
        #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
        lan_ip: Option<std::net::Ipv4Addr>,
    }

    fn targets(target: Option<ElevateTarget>) -> Vec<ElevateTarget> {
        match target {
            Some(t) => vec![t],
            None => vec![
                ElevateTarget::Trust,
                ElevateTarget::Resolver,
                ElevateTarget::Ports,
            ],
        }
    }

    pub async fn run_elevate(target: Option<ElevateTarget>, undo: bool) -> ExitCode {
        if !is_root() {
            eprintln!("kaarrot: elevate must run as root — try: sudo kaarrot elevate");
            return ExitCode::from(77);
        }

        let concrete_targets = targets(target);
        let needs_dns_health = !undo && concrete_targets.contains(&ElevateTarget::Resolver);
        let facts = match fetch_facts(needs_dns_health).await {
            Ok(f) => f,
            Err(e) => {
                eprintln!("kaarrot: {e}");
                return ExitCode::from(69);
            }
        };

        let (helper, kaarrotd) = match sibling_binaries() {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("kaarrot: {e}");
                return ExitCode::from(74);
            }
        };

        let mut any_failed = false;
        let mut trust_applied = false;
        for t in concrete_targets {
            match run_one(t, &facts, &helper, &kaarrotd, undo) {
                Ok(()) => {
                    if t == ElevateTarget::Trust {
                        trust_applied = true;
                    }
                }
                Err(e) => {
                    eprintln!("    failed: {e}");
                    any_failed = true;
                }
            }
        }
        if trust_applied {
            report_browser_trust(undo).await;
        }
        if any_failed {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        }
    }

    async fn report_browser_trust(undo: bool) {
        println!("==> Browser trust (Brave / Chrome / Firefox)");
        let req = Request::TrustBrowsers { uninstall: undo };
        for sock in socket_candidates() {
            match transport::exchange_at(&sock, &req).await {
                Ok(Response::BrowserTrust {
                    attempted,
                    succeeded,
                    certutil_missing,
                }) => {
                    if certutil_missing {
                        println!("    certutil not found - browsers were not updated.");
                        println!("    install it, then re-run `sudo kaarrot elevate trust`:");
                        println!("      Debian/Ubuntu/Zorin:  sudo apt install libnss3-tools");
                        println!("      Fedora:               sudo dnf install nss-tools");
                        println!("      Arch:                 sudo pacman -S nss");
                    } else if undo {
                        println!("    removed from {succeeded}/{attempted} browser store(s).");
                    } else if attempted == 0 {
                        println!(
                            "    no browser certificate store found yet - launch your browser \
                             once, then re-run `sudo kaarrot elevate trust`."
                        );
                    } else {
                        println!("    trusted in {succeeded}/{attempted} browser store(s).");
                    }
                    return;
                }
                Ok(other) => {
                    eprintln!("    unexpected response updating browser trust: {other:?}");
                    return;
                }
                Err(_) => {}
            }
        }
        eprintln!("    could not reach the daemon to update browser trust (is it running?).");
    }

    fn run_one(
        target: ElevateTarget,
        facts: &Facts,
        helper: &Path,
        kaarrotd: &Path,
        undo: bool,
    ) -> Result<(), ClientError> {
        #[cfg(not(target_os = "macos"))]
        if (target == ElevateTarget::Ports || target == ElevateTarget::Lan) && undo {
            println!("==> {target:?}: capabilities can't be dropped automatically.");
            println!(
                "    run manually if desired: sudo setcap -r {}",
                kaarrotd.display()
            );
            return Ok(());
        }

        if target == ElevateTarget::Trust && !undo {
            require_user_owned(&facts.ca_path, invoking_uid())?;
        }

        let inv = plan_invocation(target, facts, kaarrotd, undo)?;
        println!("==> {}", describe(target, undo, facts));

        match spawn_helper(helper, &inv)? {
            Some(0) => {
                println!("    ok");
                if !undo && (target == ElevateTarget::Ports || target == ElevateTarget::Lan) {
                    #[cfg(not(target_os = "macos"))]
                    {
                        println!(
                            "    restart the kaarrot daemon (as your user) for 80/443 to take effect."
                        );
                        println!(
                            "    note: package upgrades reset setcap — re-run `elevate ports` then."
                        );
                    }
                    #[cfg(target_os = "macos")]
                    if target == ElevateTarget::Ports {
                        println!("    the pf redirect is live now; no daemon restart needed.");
                        println!(
                            "    secure sites' HTTP→HTTPS redirects will drop the :{} port within a few seconds.",
                            facts.https_port
                        );
                    } else {
                        println!(
                            "    the LAN pf redirect is live now; other devices can reach 80/443 on {}.",
                            facts
                                .lan_ip
                                .map_or_else(|| "your LAN IP".to_owned(), |ip| ip.to_string())
                        );
                    }
                }
                Ok(())
            }
            Some(78) => {
                println!("    skipped (unsupported on this host)");
                if target == ElevateTarget::Resolver {
                    println!("    Linux resolver setup requires systemd-resolved, or NetworkManager with dnsmasq and nmcli installed.");
                }
                Ok(())
            }
            Some(65) => Err(ClientError::Refused(
                "kaarrot-helper declined: it refused to remove a certificate it couldn't \
                 confirm is kaarrot's (or the input failed validation)"
                    .to_owned(),
            )),
            Some(code) => Err(ClientError::Usage(format!(
                "kaarrot-helper exited with status {code}"
            ))),
            None => Err(ClientError::Usage(
                "kaarrot-helper was terminated by a signal".to_owned(),
            )),
        }
    }

    fn plan_invocation(
        target: ElevateTarget,
        facts: &Facts,
        kaarrotd: &Path,
        undo: bool,
    ) -> Result<HelperInvocation, ClientError> {
        #[cfg(target_os = "macos")]
        let _ = kaarrotd;
        let fp =
            || CaFingerprint::from_hex(&facts.ca_fingerprint).map_err(ClientError::Fingerprint);
        Ok(match (target, undo) {
            (ElevateTarget::Trust, false) => HelperInvocation::InstallCa {
                ca_pem_path: facts.ca_path.clone(),
                fp: fp()?,
            },
            (ElevateTarget::Trust, true) => HelperInvocation::UninstallCa { fp: fp()? },
            (ElevateTarget::Resolver, false) => {
                if let Some(error) = &facts.dns_health_error {
                    return Err(ClientError::Usage(format!(
                        "could not verify Kaarrot's DNS health before resolver elevation: {error}"
                    )));
                }
                if let Some(port) = facts.dns_unbound {
                    return Err(ClientError::Usage(format!(
                        "Kaarrot isn't serving DNS because it couldn't bind port {port} — free that port or change dns_port, then restart Kaarrot before elevating the resolver"
                    )));
                }
                HelperInvocation::InstallResolver {
                    tld: facts.tld.clone(),
                    addr: facts.dns_addr,
                }
            }
            (ElevateTarget::Resolver, true) => HelperInvocation::UninstallResolver {
                tld: facts.tld.clone(),
            },
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Ports, false) => HelperInvocation::Setcap {
                daemon_binary: kaarrotd.to_path_buf(),
            },
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Ports, true) => {
                return Err(ClientError::Usage("ports cannot be reverted".to_owned()))
            }
            #[cfg(target_os = "macos")]
            (ElevateTarget::Ports, false) => {
                if facts.http_port == 0 || facts.https_port == 0 {
                    return Err(ClientError::Usage(
                        "Kaarrot isn't serving any web ports yet (it couldn't bind them) — \
                         set working fallback ports and restart before elevating"
                            .to_owned(),
                    ));
                }
                require_rootless_web_facts(facts, PORTS_RESTART_REMEDY)?;
                HelperInvocation::InstallPortRedirect {
                    http_from: 80,
                    http_to: facts.http_port,
                    https_from: 443,
                    https_to: facts.https_port,
                }
            }
            #[cfg(target_os = "macos")]
            (ElevateTarget::Ports, true) => HelperInvocation::UninstallPortRedirect,
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Lan, false) => HelperInvocation::Setcap {
                daemon_binary: kaarrotd.to_path_buf(),
            },
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Lan, true) => {
                return Err(ClientError::Usage(
                    "lan needs no revert on Linux (setcap stays; run `kaarrot lan disable`)"
                        .to_owned(),
                ))
            }
            #[cfg(target_os = "macos")]
            (ElevateTarget::Lan, false) => {
                if facts.http_port == 0 || facts.https_port == 0 {
                    return Err(ClientError::Usage(
                        "Kaarrot isn't serving any web ports yet — set working ports and restart \
                         before elevating"
                            .to_owned(),
                    ));
                }
                require_rootless_web_facts(facts, LAN_RESTART_REMEDY)?;
                let lan_ip = facts.lan_ip.ok_or_else(|| {
                    ClientError::Usage(
                        "LAN IP unknown — run `kaarrot lan enable` (and check `kaarrot lan status`) first"
                            .to_owned(),
                    )
                })?;
                HelperInvocation::InstallLanPortRedirect {
                    lan_ip,
                    http_from: 80,
                    http_to: facts.http_port,
                    https_from: 443,
                    https_to: facts.https_port,
                }
            }
            #[cfg(target_os = "macos")]
            (ElevateTarget::Lan, true) => HelperInvocation::UninstallLanPortRedirect,
        })
    }

    #[cfg(target_os = "macos")]
    const PRIVILEGED_PORT_CEILING: u16 = 1024;

    #[cfg(target_os = "macos")]
    const PORTS_RESTART_REMEDY: &str =
        "restart it (`kaarrot restart daemon`) so it binds its rootless ports, then re-run \
         `sudo kaarrot elevate ports`; if LAN mode is on, also re-run `sudo kaarrot elevate lan`";

    #[cfg(target_os = "macos")]
    const LAN_RESTART_REMEDY: &str =
        "restart it (`kaarrot restart daemon`) so it binds its rootless ports, then re-run \
         `sudo kaarrot elevate lan` (and `sudo kaarrot elevate ports` if the host redirect has not \
         been refreshed since the restart)";

    #[cfg(target_os = "macos")]
    fn require_rootless_web_facts(facts: &Facts, remedy: &str) -> Result<(), ClientError> {
        if facts.http_port < PRIVILEGED_PORT_CEILING || facts.https_port < PRIVILEGED_PORT_CEILING {
            return Err(ClientError::Usage(format!(
                "the daemon is holding a privileged port directly (http {}, https {}); {remedy}",
                facts.http_port, facts.https_port
            )));
        }
        Ok(())
    }

    fn describe(target: ElevateTarget, undo: bool, facts: &Facts) -> String {
        match (target, undo) {
            (ElevateTarget::Trust, false) => {
                "trust: trusting the local CA in the system store".into()
            }
            (ElevateTarget::Trust, true) => {
                "trust: removing the local CA from the system store".into()
            }
            (ElevateTarget::Resolver, false) => {
                format!("resolver: routing *.{} → {}", facts.tld, facts.dns_addr)
            }
            #[cfg(target_os = "macos")]
            (ElevateTarget::Resolver, true) => format!(
                "resolver: restoring your previous *.{} resolver (or removing kaarrot's route if none was backed up)",
                facts.tld
            ),
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Resolver, true) => {
                format!("resolver: removing the *.{} route", facts.tld)
            }
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Ports, false) => "ports: granting cap_net_bind_service to kaarrotd".into(),
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Ports, true) => "ports: (no-op)".into(),
            #[cfg(target_os = "macos")]
            (ElevateTarget::Ports, false) => format!(
                "ports: installing a pf redirect 80→{}, 443→{}",
                facts.http_port, facts.https_port
            ),
            #[cfg(target_os = "macos")]
            (ElevateTarget::Ports, true) => "ports: removing the pf redirect".into(),
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Lan, false) => {
                "lan: granting cap_net_bind_service to kaarrotd (same as ports)".into()
            }
            #[cfg(not(target_os = "macos"))]
            (ElevateTarget::Lan, true) => "lan: (no-op)".into(),
            #[cfg(target_os = "macos")]
            (ElevateTarget::Lan, false) => format!(
                "lan: installing a pf LAN redirect on {} (80→{}, 443→{})",
                facts
                    .lan_ip
                    .map_or_else(|| "<unknown>".to_owned(), |ip| ip.to_string()),
                facts.http_port,
                facts.https_port
            ),
            #[cfg(target_os = "macos")]
            (ElevateTarget::Lan, true) => "lan: removing the pf LAN redirect".into(),
        }
    }

    async fn fetch_facts(needs_dns_health: bool) -> Result<Facts, ClientError> {
        let mut last_err: Option<ClientError> = None;
        for sock in socket_candidates() {
            match transport::exchange_at(&sock, &Request::DaemonInfo).await {
                Ok(Response::Info {
                    dns_addr,
                    tld,
                    ca_path,
                    ca_fingerprint,
                    http_port,
                    https_port,
                    lan_ip,
                    ..
                }) => {
                    let (dns_unbound, dns_health_error) = if needs_dns_health {
                        match transport::exchange_at(&sock, &Request::Status).await {
                            Ok(Response::Status { report }) => (report.dns_unbound, None),
                            Ok(other) => {
                                (None, Some(format!("unexpected Status response: {other:?}")))
                            }
                            Err(error) => (None, Some(error.to_string())),
                        }
                    } else {
                        (None, None)
                    };
                    return Ok(Facts {
                        dns_addr,
                        dns_unbound,
                        dns_health_error,
                        tld,
                        ca_path,
                        ca_fingerprint,
                        http_port,
                        https_port,
                        lan_ip,
                    });
                }
                Ok(other) => {
                    return Err(ClientError::Usage(format!(
                        "unexpected response to DaemonInfo: {other:?}"
                    )))
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            ClientError::DaemonUnreachable("start the kaarrot daemon first, then re-run".to_owned())
        }))
    }

    fn socket_candidates() -> Vec<PathBuf> {
        use kaarrot_platform::{ActivePaths, Paths};
        if let Some(uid) = sudo_uid() {
            return user_socket_candidates(uid);
        }
        match ActivePaths::new().resolve() {
            Ok(dirs) => vec![dirs.runtime.join("kaarrot.sock")],
            Err(_) => Vec::new(),
        }
    }

    fn user_socket_candidates(uid: u32) -> Vec<PathBuf> {
        vec![
            PathBuf::from(format!("/run/user/{uid}/kaarrot/kaarrot.sock")),
            PathBuf::from(format!("/tmp/kaarrot-{uid}/kaarrot.sock")),
        ]
    }

    pub(crate) fn sudo_uid() -> Option<u32> {
        std::env::var("SUDO_UID").ok()?.parse().ok()
    }

    fn invoking_uid() -> u32 {
        sudo_uid().unwrap_or(0)
    }

    pub(crate) fn sibling_binaries() -> Result<(PathBuf, PathBuf), ClientError> {
        let exe = std::env::current_exe()
            .map_err(|e| ClientError::Usage(format!("cannot resolve current exe: {e}")))?;
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        let dir = exe
            .parent()
            .ok_or_else(|| ClientError::Usage("current exe has no parent directory".to_owned()))?;
        Ok((dir.join("kaarrot-helper"), dir.join("kaarrotd")))
    }

    fn require_user_owned(path: &Path, uid: u32) -> Result<(), ClientError> {
        use std::os::unix::fs::MetadataExt;
        let md = std::fs::metadata(path)
            .map_err(|e| ClientError::Usage(format!("cannot stat {}: {e}", path.display())))?;
        if md.uid() != uid {
            return Err(ClientError::Usage(format!(
                "{} is not owned by uid {uid}; refusing to trust it",
                path.display()
            )));
        }
        if md.mode() & 0o022 != 0 {
            return Err(ClientError::Usage(format!(
                "{} is group/world-writable; refusing to trust it",
                path.display()
            )));
        }
        Ok(())
    }

    pub(crate) fn spawn_helper(
        helper: &Path,
        inv: &HelperInvocation,
    ) -> Result<Option<i32>, ClientError> {
        let status = Command::new(helper)
            .env_clear()
            .args(inv.to_argv())
            .status()
            .map_err(|e| ClientError::Usage(format!("cannot run {}: {e}", helper.display())))?;
        Ok(status.code())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn is_root() -> bool {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    let rest = l.strip_prefix("Uid:")?;
                    rest.split_whitespace().nth(1)?.parse::<u32>().ok()
                })
            })
            .is_some_and(|euid| euid == 0)
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    pub(crate) fn is_root() -> bool {
        Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some_and(|euid| euid == 0)
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
    mod tests {
        use super::*;

        fn facts() -> Facts {
            Facts {
                dns_addr: "127.0.0.1:1053".parse().unwrap(),
                dns_unbound: None,
                dns_health_error: None,
                tld: "test".into(),
                ca_path: PathBuf::from("/home/u/.local/share/kaarrot/ca.cert.pem"),
                ca_fingerprint: "ab".repeat(32),
                http_port: 8080,
                https_port: 8443,
                lan_ip: Some("192.168.1.42".parse().unwrap()),
            }
        }

        fn argv(inv: &HelperInvocation) -> Vec<String> {
            inv.to_argv()
                .into_iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect()
        }

        #[test]
        fn user_socket_candidates_are_uid_based() {
            let c = user_socket_candidates(1000);
            assert_eq!(c[0], PathBuf::from("/run/user/1000/kaarrot/kaarrot.sock"));
            assert_eq!(c[1], PathBuf::from("/tmp/kaarrot-1000/kaarrot.sock"));
        }

        #[test]
        fn trust_install_maps_to_install_ca() {
            let f = facts();
            let inv =
                plan_invocation(ElevateTarget::Trust, &f, Path::new("/x/kaarrotd"), false).unwrap();
            let a = argv(&inv);
            assert_eq!(a[0], "install-ca");
            assert!(a.contains(&"--pem".to_string()));
            assert!(a.contains(&f.ca_path.to_string_lossy().into_owned()));
            assert!(a.contains(&"--fingerprint".to_string()));
            assert!(a.contains(&"ab".repeat(32)));
        }

        #[test]
        fn trust_uninstall_maps_to_uninstall_ca() {
            let inv = plan_invocation(ElevateTarget::Trust, &facts(), Path::new("/x/kaarrotd"), true)
                .unwrap();
            assert_eq!(argv(&inv)[0], "uninstall-ca");
        }

        #[test]
        fn resolver_maps_to_install_resolver_with_addr() {
            let inv = plan_invocation(
                ElevateTarget::Resolver,
                &facts(),
                Path::new("/x/kaarrotd"),
                false,
            )
            .unwrap();
            let a = argv(&inv);
            assert_eq!(a[0], "install-resolver");
            assert!(a.contains(&"test".to_string()));
            assert!(a.contains(&"127.0.0.1:1053".to_string()));
        }

        #[test]
        fn resolver_install_rejects_unbound_dns_with_actionable_port() {
            let mut f = facts();
            f.dns_unbound = Some(1053);
            let error = plan_invocation(ElevateTarget::Resolver, &f, Path::new("/x/kaarrotd"), false)
                .unwrap_err();
            let message = error.to_string();
            assert!(message.contains("couldn't bind port 1053"));
            assert!(message.contains("restart Kaarrot"));
        }

        #[test]
        fn resolver_status_failure_is_scoped_to_resolver_install() {
            let mut f = facts();
            f.dns_health_error = Some("status timed out".to_owned());
            assert!(
                plan_invocation(ElevateTarget::Resolver, &f, Path::new("/x/kaarrotd"), false,)
                    .is_err()
            );
            assert!(
                plan_invocation(ElevateTarget::Trust, &f, Path::new("/x/kaarrotd"), false,).is_ok()
            );
        }

        #[cfg(not(target_os = "macos"))]
        #[test]
        fn ports_maps_to_setcap_on_local_kaarrotd() {
            let inv = plan_invocation(ElevateTarget::Ports, &facts(), Path::new("/x/kaarrotd"), false)
                .unwrap();
            let a = argv(&inv);
            assert_eq!(a[0], "setcap");
            assert!(a.contains(&"/x/kaarrotd".to_string()));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn ports_maps_to_port_redirect_with_bound_ports() {
            let inv = plan_invocation(ElevateTarget::Ports, &facts(), Path::new("/x/kaarrotd"), false)
                .unwrap();
            let a = argv(&inv);
            assert_eq!(a[0], "install-port-redirect");
            assert!(a.contains(&"80".to_string()));
            assert!(a.contains(&"8080".to_string()));
            assert!(a.contains(&"443".to_string()));
            assert!(a.contains(&"8443".to_string()));

            let undo = plan_invocation(ElevateTarget::Ports, &facts(), Path::new("/x/kaarrotd"), true)
                .unwrap();
            assert_eq!(argv(&undo)[0], "uninstall-port-redirect");
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn macos_elevate_rejects_privileged_bound_ports() {
            let mut f = facts();
            f.http_port = 80;
            f.https_port = 443;

            let ports_err = plan_invocation(ElevateTarget::Ports, &f, Path::new("/x/kaarrotd"), false)
                .unwrap_err();
            let ports_msg = ports_err.to_string();
            assert!(ports_msg.contains("privileged port"), "{ports_msg}");
            assert!(ports_msg.contains("elevate ports"), "{ports_msg}");

            let lan_err =
                plan_invocation(ElevateTarget::Lan, &f, Path::new("/x/kaarrotd"), false).unwrap_err();
            let lan_msg = lan_err.to_string();
            assert!(lan_msg.contains("privileged port"), "{lan_msg}");
            assert!(lan_msg.contains("elevate lan"), "{lan_msg}");
        }

        #[test]
        fn targets_none_expands_to_all_three_in_order() {
            assert_eq!(
                targets(None),
                vec![
                    ElevateTarget::Trust,
                    ElevateTarget::Resolver,
                    ElevateTarget::Ports
                ]
            );
            assert_eq!(
                targets(Some(ElevateTarget::Resolver)),
                vec![ElevateTarget::Resolver]
            );
        }
    }
}
