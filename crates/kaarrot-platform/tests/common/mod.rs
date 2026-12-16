#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::cell::RefCell;
use std::net::SocketAddr;
use std::path::PathBuf;

use kaarrot_platform::{
    BoundPort, BrowserCaTrust, CaFingerprint, NssOutcome, Paths, PlatformDirs, PlatformError,
    PortBinder, PortPair, ResolverInstaller, TrustStore,
};

#[derive(Debug, Clone)]
pub struct MockPaths(pub PlatformDirs);

impl MockPaths {
    pub fn under_tempdir(base: &std::path::Path) -> Self {
        Self(PlatformDirs {
            config: base.join("config"),
            data: base.join("data"),
            state: base.join("state"),
            cache: base.join("cache"),
            runtime: base.join("runtime"),
        })
    }
}

impl Paths for MockPaths {
    fn resolve(&self) -> Result<PlatformDirs, PlatformError> {
        Ok(self.0.clone())
    }
}

#[derive(Debug, Default)]
pub struct MockTrustStore {
    pub installed: RefCell<Vec<CaFingerprint>>,
    pub nss_calls: RefCell<usize>,
    pub nss_uninstall_calls: RefCell<usize>,
    pub browser_trust: Option<BrowserCaTrust>,
}

impl TrustStore for MockTrustStore {
    fn install_system(&self, _: &str, fp: &CaFingerprint) -> Result<(), PlatformError> {
        self.installed.borrow_mut().push(*fp);
        Ok(())
    }

    fn uninstall_system(&self, fp: &CaFingerprint) -> Result<(), PlatformError> {
        self.installed.borrow_mut().retain(|x| x != fp);
        Ok(())
    }

    fn is_present_system(&self, fp: &CaFingerprint) -> Result<bool, PlatformError> {
        Ok(self.installed.borrow().contains(fp))
    }

    fn install_firefox_nss(&self, _: &std::path::Path) -> Result<NssOutcome, PlatformError> {
        *self.nss_calls.borrow_mut() += 1;
        Ok(NssOutcome {
            profiles_attempted: 0,
            profiles_succeeded: 0,
            failures: vec![],
            certutil_missing: true,
        })
    }

    fn uninstall_firefox_nss(&self) -> Result<NssOutcome, PlatformError> {
        *self.nss_uninstall_calls.borrow_mut() += 1;
        Ok(NssOutcome {
            profiles_attempted: 0,
            profiles_succeeded: 0,
            failures: vec![],
            certutil_missing: true,
        })
    }

    fn browser_ca_trust(&self, _: &CaFingerprint) -> Result<BrowserCaTrust, PlatformError> {
        Ok(self.browser_trust.unwrap_or(BrowserCaTrust::Untrusted))
    }

    fn system_root_bundle(&self) -> Result<Option<String>, PlatformError> {
        Ok(None)
    }
}

#[derive(Debug, Default)]
pub struct MockResolverInstaller {
    pub installed: RefCell<Vec<(String, SocketAddr)>>,
}

impl ResolverInstaller for MockResolverInstaller {
    fn install(&self, tld: &str, addr: SocketAddr) -> Result<(), PlatformError> {
        self.installed.borrow_mut().push((tld.to_owned(), addr));
        Ok(())
    }

    fn uninstall(&self, tld: &str) -> Result<(), PlatformError> {
        self.installed.borrow_mut().retain(|(t, _)| t != tld);
        Ok(())
    }

    fn is_installed(&self, tld: &str, addr: SocketAddr) -> Result<bool, PlatformError> {
        Ok(self
            .installed
            .borrow()
            .iter()
            .any(|(t, a)| t == tld && *a == addr))
    }
}

#[derive(Debug, Default)]
pub struct MockPortBinder;

impl PortBinder for MockPortBinder {
    fn bind(&self, port: u16) -> Result<BoundPort, PlatformError> {
        std::net::TcpListener::bind(("127.0.0.1", port))
            .map(|listener| BoundPort { listener })
            .map_err(|source| PlatformError::Bind { port, source })
    }

    fn bind_pair(
        &self,
        _lan: bool,
        desired: (u16, u16),
        _fallback: (u16, u16),
    ) -> Result<PortPair, PlatformError> {
        Ok(PortPair {
            http: self.bind(desired.0)?,
            https: self.bind(desired.1)?,
        })
    }
}

pub fn _all_mocks_compile() {
    fn assert_paths<T: Paths>() {}
    fn assert_trust<T: TrustStore>() {}
    fn assert_resolver<T: ResolverInstaller>() {}
    fn assert_binder<T: PortBinder>() {}
    assert_paths::<MockPaths>();
    assert_trust::<MockTrustStore>();
    assert_resolver::<MockResolverInstaller>();
    assert_binder::<MockPortBinder>();
}

#[must_use]
pub fn random_fingerprint(seed: u8) -> CaFingerprint {
    CaFingerprint::new([seed; 32])
}

pub type Path = PathBuf;
