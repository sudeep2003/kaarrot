use std::ffi::{OsStr, OsString};
use std::net::SocketAddr;
use std::path::PathBuf;

use crate::osal::error::ops;
use crate::osal::trust_store::CaFingerprint;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ArgvParseError {
    #[error("argv empty")]
    Empty,
    #[error("unknown operation tag: {0:?}")]
    UnknownOp(OsString),
    #[error("missing required flag for {op}: {flag}")]
    MissingFlag {
        op: &'static str,
        flag: &'static str,
    },
    #[error("unknown flag for {op}: {flag:?}")]
    UnknownFlag {
        op: &'static str,
        flag: OsString,
    },
    #[error("missing value after flag {flag}")]
    MissingValue {
        flag: &'static str,
    },
    #[error("invalid fingerprint hex (need 64 lowercase hex chars)")]
    BadFingerprint,
    #[error("invalid socket address: {0:?}")]
    BadAddr(OsString),
    #[error("invalid port for flag {flag}: {value:?}")]
    BadPort {
        flag: &'static str,
        value: OsString,
    },
    #[error("trailing argv after parse: {0:?}")]
    Trailing(OsString),
    #[error("non-utf8 value for flag {flag}")]
    NonUtf8 {
        flag: &'static str,
    },
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum HelperInvocation {
    InstallCa {
        ca_pem_path: PathBuf,
        fp: CaFingerprint,
    },
    UninstallCa {
        fp: CaFingerprint,
    },
    InstallResolver {
        tld: String,
        addr: SocketAddr,
    },
    UninstallResolver {
        tld: String,
    },
    Setcap {
        daemon_binary: PathBuf,
    },
    InstallPortRedirect {
        http_from: u16,
        http_to: u16,
        https_from: u16,
        https_to: u16,
    },
    UninstallPortRedirect,
    InstallLanPortRedirect {
        lan_ip: std::net::Ipv4Addr,
        http_from: u16,
        http_to: u16,
        https_from: u16,
        https_to: u16,
    },
    UninstallLanPortRedirect,
}

impl HelperInvocation {
    pub fn from_argv(argv: &[OsString]) -> Result<Self, ArgvParseError> {
        let (head, rest) = argv.split_first().ok_or(ArgvParseError::Empty)?;
        let op = head
            .to_str()
            .ok_or_else(|| ArgvParseError::UnknownOp(head.clone()))?;
        match op {
            t if t == ops::INSTALL_CA => parse_install_ca(rest),
            t if t == ops::UNINSTALL_CA => parse_uninstall_ca(rest),
            t if t == ops::INSTALL_RESOLVER => parse_install_resolver(rest),
            t if t == ops::UNINSTALL_RESOLVER => parse_uninstall_resolver(rest),
            t if t == ops::SETCAP => parse_setcap(rest),
            t if t == ops::INSTALL_PORT_REDIRECT => parse_install_port_redirect(rest),
            t if t == ops::UNINSTALL_PORT_REDIRECT => parse_uninstall_port_redirect(rest),
            t if t == ops::INSTALL_LAN_PORT_REDIRECT => parse_install_lan_port_redirect(rest),
            t if t == ops::UNINSTALL_LAN_PORT_REDIRECT => parse_uninstall_lan_port_redirect(rest),
            _ => Err(ArgvParseError::UnknownOp(head.clone())),
        }
    }

    #[must_use]
    pub fn to_argv(&self) -> Vec<OsString> {
        let mut v: Vec<OsString> = Vec::new();
        match self {
            Self::InstallCa { ca_pem_path, fp } => {
                v.push(OsString::from(ops::INSTALL_CA));
                v.push(OsString::from("--pem"));
                v.push(ca_pem_path.clone().into_os_string());
                v.push(OsString::from("--fingerprint"));
                v.push(OsString::from(fp.to_hex()));
            }
            Self::UninstallCa { fp } => {
                v.push(OsString::from(ops::UNINSTALL_CA));
                v.push(OsString::from("--fingerprint"));
                v.push(OsString::from(fp.to_hex()));
            }
            Self::InstallResolver { tld, addr } => {
                v.push(OsString::from(ops::INSTALL_RESOLVER));
                v.push(OsString::from("--tld"));
                v.push(OsString::from(tld));
                v.push(OsString::from("--addr"));
                v.push(OsString::from(addr.to_string()));
            }
            Self::UninstallResolver { tld } => {
                v.push(OsString::from(ops::UNINSTALL_RESOLVER));
                v.push(OsString::from("--tld"));
                v.push(OsString::from(tld));
            }
            Self::Setcap { daemon_binary } => {
                v.push(OsString::from(ops::SETCAP));
                v.push(OsString::from("--binary"));
                v.push(daemon_binary.clone().into_os_string());
            }
            Self::InstallPortRedirect {
                http_from,
                http_to,
                https_from,
                https_to,
            } => {
                v.push(OsString::from(ops::INSTALL_PORT_REDIRECT));
                v.push(OsString::from("--http-from"));
                v.push(OsString::from(http_from.to_string()));
                v.push(OsString::from("--http-to"));
                v.push(OsString::from(http_to.to_string()));
                v.push(OsString::from("--https-from"));
                v.push(OsString::from(https_from.to_string()));
                v.push(OsString::from("--https-to"));
                v.push(OsString::from(https_to.to_string()));
            }
            Self::UninstallPortRedirect => {
                v.push(OsString::from(ops::UNINSTALL_PORT_REDIRECT));
            }
            Self::InstallLanPortRedirect {
                lan_ip,
                http_from,
                http_to,
                https_from,
                https_to,
            } => {
                v.push(OsString::from(ops::INSTALL_LAN_PORT_REDIRECT));
                v.push(OsString::from("--lan-ip"));
                v.push(OsString::from(lan_ip.to_string()));
                v.push(OsString::from("--http-from"));
                v.push(OsString::from(http_from.to_string()));
                v.push(OsString::from("--http-to"));
                v.push(OsString::from(http_to.to_string()));
                v.push(OsString::from("--https-from"));
                v.push(OsString::from(https_from.to_string()));
                v.push(OsString::from("--https-to"));
                v.push(OsString::from(https_to.to_string()));
            }
            Self::UninstallLanPortRedirect => {
                v.push(OsString::from(ops::UNINSTALL_LAN_PORT_REDIRECT));
            }
        }
        v
    }
}

fn next_pair<'a>(iter: &mut std::slice::Iter<'a, OsString>) -> Option<(&'a OsStr, &'a OsString)> {
    let flag = iter.next()?;
    Some((flag.as_os_str(), iter.next()?))
}

fn require_utf8(value: &OsStr, flag: &'static str) -> Result<String, ArgvParseError> {
    value
        .to_str()
        .map(str::to_owned)
        .ok_or(ArgvParseError::NonUtf8 { flag })
}

fn parse_fingerprint(value: &OsStr) -> Result<CaFingerprint, ArgvParseError> {
    let s = value.to_str().ok_or(ArgvParseError::BadFingerprint)?;
    CaFingerprint::from_hex(s).map_err(|_| ArgvParseError::BadFingerprint)
}

fn parse_install_ca(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut pem: Option<PathBuf> = None;
    let mut fp: Option<CaFingerprint> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--pem") => pem = Some(PathBuf::from(value)),
            Some("--fingerprint") => fp = Some(parse_fingerprint(value)?),
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::INSTALL_CA,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let pem = pem.ok_or(ArgvParseError::MissingFlag {
        op: ops::INSTALL_CA,
        flag: "--pem",
    })?;
    let fp = fp.ok_or(ArgvParseError::MissingFlag {
        op: ops::INSTALL_CA,
        flag: "--fingerprint",
    })?;
    Ok(HelperInvocation::InstallCa {
        ca_pem_path: pem,
        fp,
    })
}

fn parse_uninstall_ca(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut fp: Option<CaFingerprint> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--fingerprint") => fp = Some(parse_fingerprint(value)?),
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::UNINSTALL_CA,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let fp = fp.ok_or(ArgvParseError::MissingFlag {
        op: ops::UNINSTALL_CA,
        flag: "--fingerprint",
    })?;
    Ok(HelperInvocation::UninstallCa { fp })
}

fn parse_install_resolver(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut tld: Option<String> = None;
    let mut addr: Option<SocketAddr> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--tld") => tld = Some(require_utf8(value, "--tld")?),
            Some("--addr") => {
                let s = require_utf8(value, "--addr")?;
                addr = Some(
                    s.parse()
                        .map_err(|_| ArgvParseError::BadAddr(value.clone()))?,
                );
            }
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::INSTALL_RESOLVER,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let tld = tld.ok_or(ArgvParseError::MissingFlag {
        op: ops::INSTALL_RESOLVER,
        flag: "--tld",
    })?;
    let addr = addr.ok_or(ArgvParseError::MissingFlag {
        op: ops::INSTALL_RESOLVER,
        flag: "--addr",
    })?;
    Ok(HelperInvocation::InstallResolver { tld, addr })
}

fn parse_uninstall_resolver(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut tld: Option<String> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--tld") => tld = Some(require_utf8(value, "--tld")?),
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::UNINSTALL_RESOLVER,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let tld = tld.ok_or(ArgvParseError::MissingFlag {
        op: ops::UNINSTALL_RESOLVER,
        flag: "--tld",
    })?;
    Ok(HelperInvocation::UninstallResolver { tld })
}

fn parse_setcap(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut binary: Option<PathBuf> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--binary") => binary = Some(PathBuf::from(value)),
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::SETCAP,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let binary = binary.ok_or(ArgvParseError::MissingFlag {
        op: ops::SETCAP,
        flag: "--binary",
    })?;
    Ok(HelperInvocation::Setcap {
        daemon_binary: binary,
    })
}

fn parse_port(value: &OsStr, flag: &'static str) -> Result<u16, ArgvParseError> {
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ArgvParseError::BadPort {
            flag,
            value: value.to_owned(),
        })
}

#[allow(clippy::similar_names)]
fn parse_install_port_redirect(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut http_from: Option<u16> = None;
    let mut http_to: Option<u16> = None;
    let mut https_from: Option<u16> = None;
    let mut https_to: Option<u16> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--http-from") => http_from = Some(parse_port(value, "--http-from")?),
            Some("--http-to") => http_to = Some(parse_port(value, "--http-to")?),
            Some("--https-from") => https_from = Some(parse_port(value, "--https-from")?),
            Some("--https-to") => https_to = Some(parse_port(value, "--https-to")?),
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::INSTALL_PORT_REDIRECT,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let miss = |flag| ArgvParseError::MissingFlag {
        op: ops::INSTALL_PORT_REDIRECT,
        flag,
    };
    Ok(HelperInvocation::InstallPortRedirect {
        http_from: http_from.ok_or(miss("--http-from"))?,
        http_to: http_to.ok_or(miss("--http-to"))?,
        https_from: https_from.ok_or(miss("--https-from"))?,
        https_to: https_to.ok_or(miss("--https-to"))?,
    })
}

fn parse_uninstall_port_redirect(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    if let Some(trailing) = rest.first() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    Ok(HelperInvocation::UninstallPortRedirect)
}

fn parse_lan_ip(value: &OsStr) -> Result<std::net::Ipv4Addr, ArgvParseError> {
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|ip: &std::net::Ipv4Addr| !ip.is_loopback() && !ip.is_unspecified())
        .ok_or_else(|| ArgvParseError::BadAddr(value.to_owned()))
}

#[allow(clippy::similar_names)]
fn parse_install_lan_port_redirect(rest: &[OsString]) -> Result<HelperInvocation, ArgvParseError> {
    let mut lan_ip: Option<std::net::Ipv4Addr> = None;
    let mut http_from: Option<u16> = None;
    let mut http_to: Option<u16> = None;
    let mut https_from: Option<u16> = None;
    let mut https_to: Option<u16> = None;
    let mut iter = rest.iter();
    while let Some((flag, value)) = next_pair(&mut iter) {
        match flag.to_str() {
            Some("--lan-ip") => lan_ip = Some(parse_lan_ip(value)?),
            Some("--http-from") => http_from = Some(parse_port(value, "--http-from")?),
            Some("--http-to") => http_to = Some(parse_port(value, "--http-to")?),
            Some("--https-from") => https_from = Some(parse_port(value, "--https-from")?),
            Some("--https-to") => https_to = Some(parse_port(value, "--https-to")?),
            _ => {
                return Err(ArgvParseError::UnknownFlag {
                    op: ops::INSTALL_LAN_PORT_REDIRECT,
                    flag: flag.to_owned(),
                });
            }
        }
    }
    if let Some(trailing) = iter.next() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    let miss = |flag| ArgvParseError::MissingFlag {
        op: ops::INSTALL_LAN_PORT_REDIRECT,
        flag,
    };
    Ok(HelperInvocation::InstallLanPortRedirect {
        lan_ip: lan_ip.ok_or(miss("--lan-ip"))?,
        http_from: http_from.ok_or(miss("--http-from"))?,
        http_to: http_to.ok_or(miss("--http-to"))?,
        https_from: https_from.ok_or(miss("--https-from"))?,
        https_to: https_to.ok_or(miss("--https-to"))?,
    })
}

fn parse_uninstall_lan_port_redirect(
    rest: &[OsString],
) -> Result<HelperInvocation, ArgvParseError> {
    if let Some(trailing) = rest.first() {
        return Err(ArgvParseError::Trailing(trailing.clone()));
    }
    Ok(HelperInvocation::UninstallLanPortRedirect)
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

    fn argv_strs(inv: &HelperInvocation) -> Vec<String> {
        inv.to_argv()
            .into_iter()
            .map(|o| o.into_string().unwrap())
            .collect()
    }

    #[test]
    fn install_ca_argv_shape() {
        let inv = HelperInvocation::InstallCa {
            ca_pem_path: PathBuf::from("/run/user/1000/kaarrot/ca.pem"),
            fp: CaFingerprint::new([0xAB; 32]),
        };
        assert_eq!(
            argv_strs(&inv),
            vec![
                "install-ca",
                "--pem",
                "/run/user/1000/kaarrot/ca.pem",
                "--fingerprint",
                &"ab".repeat(32),
            ]
        );
    }

    #[test]
    fn uninstall_ca_argv_shape() {
        let inv = HelperInvocation::UninstallCa {
            fp: CaFingerprint::new([0x12; 32]),
        };
        assert_eq!(
            argv_strs(&inv),
            vec!["uninstall-ca", "--fingerprint", &"12".repeat(32)]
        );
    }

    #[test]
    fn install_resolver_argv_shape() {
        let inv = HelperInvocation::InstallResolver {
            tld: "test".to_string(),
            addr: "127.0.0.1:5353".parse().unwrap(),
        };
        assert_eq!(
            argv_strs(&inv),
            vec![
                "install-resolver",
                "--tld",
                "test",
                "--addr",
                "127.0.0.1:5353"
            ]
        );
    }

    #[test]
    fn uninstall_resolver_argv_shape() {
        let inv = HelperInvocation::UninstallResolver {
            tld: "test".to_string(),
        };
        assert_eq!(argv_strs(&inv), vec!["uninstall-resolver", "--tld", "test"]);
    }

    #[test]
    fn setcap_argv_shape() {
        let inv = HelperInvocation::Setcap {
            daemon_binary: PathBuf::from("/usr/bin/kaarrotd"),
        };
        assert_eq!(
            argv_strs(&inv),
            vec!["setcap", "--binary", "/usr/bin/kaarrotd"]
        );
    }

    #[test]
    fn install_port_redirect_argv_shape() {
        let inv = HelperInvocation::InstallPortRedirect {
            http_from: 80,
            http_to: 8080,
            https_from: 443,
            https_to: 8443,
        };
        assert_eq!(
            argv_strs(&inv),
            vec![
                "install-port-redirect",
                "--http-from",
                "80",
                "--http-to",
                "8080",
                "--https-from",
                "443",
                "--https-to",
                "8443",
            ]
        );
    }

    #[test]
    fn uninstall_port_redirect_argv_shape() {
        let inv = HelperInvocation::UninstallPortRedirect;
        assert_eq!(argv_strs(&inv), vec!["uninstall-port-redirect"]);
    }

    #[test]
    fn install_port_redirect_roundtrips() {
        let inv = HelperInvocation::InstallPortRedirect {
            http_from: 80,
            http_to: 8080,
            https_from: 443,
            https_to: 8443,
        };
        let parsed = HelperInvocation::from_argv(&inv.to_argv()).unwrap();
        assert!(matches!(
            parsed,
            HelperInvocation::InstallPortRedirect {
                http_from: 80,
                http_to: 8080,
                https_from: 443,
                https_to: 8443,
            }
        ));
    }

    #[test]
    fn uninstall_port_redirect_roundtrips() {
        let inv = HelperInvocation::UninstallPortRedirect;
        let parsed = HelperInvocation::from_argv(&inv.to_argv()).unwrap();
        assert!(matches!(parsed, HelperInvocation::UninstallPortRedirect));
    }

    #[test]
    fn fingerprint_in_argv_is_lowercase_hex_64_chars() {
        let inv = HelperInvocation::UninstallCa {
            fp: CaFingerprint::new([0xFF; 32]),
        };
        let v = argv_strs(&inv);
        let fp_str = &v[2];
        assert_eq!(fp_str.len(), 64);
        assert!(fp_str.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(fp_str.chars().all(|c| !c.is_ascii_uppercase()));
    }

    #[test]
    fn ipv6_address_renders_via_display() {
        let inv = HelperInvocation::InstallResolver {
            tld: "test".to_string(),
            addr: "[::1]:53".parse().unwrap(),
        };
        let v = argv_strs(&inv);
        assert_eq!(v[4], "[::1]:53");
    }

    fn argv(elements: &[&str]) -> Vec<OsString> {
        elements.iter().map(|s| OsString::from(*s)).collect()
    }

    #[test]
    fn from_argv_empty_rejected() {
        assert!(matches!(
            HelperInvocation::from_argv(&[]),
            Err(ArgvParseError::Empty)
        ));
    }

    #[test]
    fn from_argv_unknown_op_rejected() {
        let v = argv(&["bogus-op"]);
        assert!(matches!(
            HelperInvocation::from_argv(&v),
            Err(ArgvParseError::UnknownOp(_))
        ));
    }

    #[test]
    fn from_argv_install_ca_happy_path() {
        let v = argv(&[
            "install-ca",
            "--pem",
            "/run/kaarrot/ca.pem",
            "--fingerprint",
            &"ab".repeat(32),
        ]);
        let inv = HelperInvocation::from_argv(&v).unwrap();
        match inv {
            HelperInvocation::InstallCa { ca_pem_path, fp } => {
                assert_eq!(ca_pem_path, PathBuf::from("/run/kaarrot/ca.pem"));
                assert_eq!(fp, CaFingerprint::new([0xAB; 32]));
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn from_argv_install_ca_missing_pem() {
        let v = argv(&["install-ca", "--fingerprint", &"ab".repeat(32)]);
        let err = HelperInvocation::from_argv(&v).unwrap_err();
        assert!(matches!(
            err,
            ArgvParseError::MissingFlag { flag: "--pem", .. }
        ));
    }

    #[test]
    fn from_argv_install_ca_missing_fingerprint() {
        let v = argv(&["install-ca", "--pem", "/x"]);
        let err = HelperInvocation::from_argv(&v).unwrap_err();
        assert!(matches!(
            err,
            ArgvParseError::MissingFlag {
                flag: "--fingerprint",
                ..
            }
        ));
    }

    #[test]
    fn from_argv_install_ca_bad_fingerprint_short() {
        let v = argv(&["install-ca", "--pem", "/x", "--fingerprint", "abc"]);
        assert!(matches!(
            HelperInvocation::from_argv(&v),
            Err(ArgvParseError::BadFingerprint)
        ));
    }

    #[test]
    fn from_argv_install_ca_bad_fingerprint_uppercase() {
        let v = argv(&[
            "install-ca",
            "--pem",
            "/x",
            "--fingerprint",
            &"AB".repeat(32),
        ]);
        assert!(matches!(
            HelperInvocation::from_argv(&v),
            Err(ArgvParseError::BadFingerprint)
        ));
    }

    #[test]
    fn from_argv_install_ca_unknown_flag() {
        let v = argv(&[
            "install-ca",
            "--pem",
            "/x",
            "--fingerprint",
            &"ab".repeat(32),
            "--rogue",
            "y",
        ]);
        let err = HelperInvocation::from_argv(&v).unwrap_err();
        assert!(matches!(err, ArgvParseError::UnknownFlag { .. }));
    }

    #[test]
    fn from_argv_uninstall_ca_happy_path() {
        let v = argv(&["uninstall-ca", "--fingerprint", &"12".repeat(32)]);
        let inv = HelperInvocation::from_argv(&v).unwrap();
        assert!(matches!(inv, HelperInvocation::UninstallCa { .. }));
    }

    #[test]
    fn from_argv_install_resolver_happy_path() {
        let v = argv(&[
            "install-resolver",
            "--tld",
            "test",
            "--addr",
            "127.0.0.1:5353",
        ]);
        let inv = HelperInvocation::from_argv(&v).unwrap();
        match inv {
            HelperInvocation::InstallResolver { tld, addr } => {
                assert_eq!(tld, "test");
                assert_eq!(addr.to_string(), "127.0.0.1:5353");
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn from_argv_install_resolver_bad_addr() {
        let v = argv(&["install-resolver", "--tld", "test", "--addr", "not-an-addr"]);
        assert!(matches!(
            HelperInvocation::from_argv(&v),
            Err(ArgvParseError::BadAddr(_))
        ));
    }

    #[test]
    fn from_argv_uninstall_resolver_happy_path() {
        let v = argv(&["uninstall-resolver", "--tld", "test"]);
        let inv = HelperInvocation::from_argv(&v).unwrap();
        assert!(matches!(inv, HelperInvocation::UninstallResolver { .. }));
    }

    #[test]
    fn from_argv_setcap_happy_path() {
        let v = argv(&["setcap", "--binary", "/usr/bin/kaarrotd"]);
        let inv = HelperInvocation::from_argv(&v).unwrap();
        match inv {
            HelperInvocation::Setcap { daemon_binary } => {
                assert_eq!(daemon_binary, PathBuf::from("/usr/bin/kaarrotd"));
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn from_argv_setcap_missing_value_after_flag() {
        let v = argv(&["setcap", "--binary"]);
        let err = HelperInvocation::from_argv(&v).unwrap_err();
        assert!(matches!(
            err,
            ArgvParseError::MissingFlag {
                flag: "--binary",
                ..
            }
        ));
    }

    #[test]
    fn roundtrip_install_ca() {
        let inv = HelperInvocation::InstallCa {
            ca_pem_path: PathBuf::from("/x/ca.pem"),
            fp: CaFingerprint::new([0xCD; 32]),
        };
        let argv = inv.to_argv();
        let parsed = HelperInvocation::from_argv(&argv).unwrap();
        match (inv, parsed) {
            (
                HelperInvocation::InstallCa {
                    ca_pem_path: orig_path,
                    fp: orig_fp,
                },
                HelperInvocation::InstallCa {
                    ca_pem_path: back_path,
                    fp: back_fp,
                },
            ) => {
                assert_eq!(orig_path, back_path);
                assert_eq!(orig_fp, back_fp);
            }
            _ => panic!("variant mismatch"),
        }
    }

    #[test]
    fn roundtrip_every_variant() {
        let cases: &[HelperInvocation] = &[
            HelperInvocation::InstallCa {
                ca_pem_path: PathBuf::from("/x"),
                fp: CaFingerprint::new([1u8; 32]),
            },
            HelperInvocation::UninstallCa {
                fp: CaFingerprint::new([2u8; 32]),
            },
            HelperInvocation::InstallResolver {
                tld: "test".into(),
                addr: "127.0.0.1:53".parse().unwrap(),
            },
            HelperInvocation::UninstallResolver { tld: "test".into() },
            HelperInvocation::Setcap {
                daemon_binary: PathBuf::from("/usr/bin/kaarrotd"),
            },
        ];
        for inv in cases {
            let v = inv.to_argv();
            let back = HelperInvocation::from_argv(&v).expect("round-trip parse");
            assert_eq!(inv.to_argv(), back.to_argv());
        }
    }
}
