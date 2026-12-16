use serde::Deserialize;

use crate::base::error::ServiceError;
use crate::base::version::ServiceVersion;

pub const LISTING_SCHEMA: u32 = 1;

#[derive(Debug, Deserialize)]
struct Listing {
    schema: u32,
    #[serde(default)]
    services: std::collections::BTreeMap<String, ServiceEntry>,
}

#[derive(Debug, Deserialize)]
struct ServiceEntry {
    #[serde(default)]
    versions: Vec<VersionEntry>,
}

#[derive(Debug, Deserialize)]
struct VersionEntry {
    version: String,
    #[serde(default)]
    platforms: Vec<String>,
}

fn parse_listing(listing: &str) -> Result<Listing, ServiceError> {
    let parsed: Listing =
        serde_json::from_str(listing).map_err(|e| ServiceError::ListingParse {
            detail: e.to_string(),
        })?;
    if parsed.schema != LISTING_SCHEMA {
        return Err(ServiceError::UnsupportedListingSchema {
            found: parsed.schema,
            supported: LISTING_SCHEMA,
        });
    }
    Ok(parsed)
}

pub const SERVICES_BASE_URL: &str =
    "https://github.com/forjedio/kaarrot-services/releases/download/services";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Macos,
}

impl Os {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Macos => "macos",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub service: String,
    pub version: ServiceVersion,
    pub url: String,
}

#[must_use]
pub fn platform_token(os: Os, arch: Arch) -> String {
    format!("{}-{}", os.as_str(), arch.as_str())
}

#[must_use]
pub fn artifact_filename(service: &str, version: &ServiceVersion, os: Os, arch: Arch) -> String {
    format!(
        "{}-{}-{}-{}.tar.gz",
        service,
        version.as_str(),
        os.as_str(),
        arch.as_str()
    )
}

#[must_use]
pub fn artifact_url(service: &str, version: &ServiceVersion, os: Os, arch: Arch) -> String {
    format!(
        "{SERVICES_BASE_URL}/{}",
        artifact_filename(service, version, os, arch)
    )
}

#[must_use]
pub fn listing_url() -> String {
    format!("{SERVICES_BASE_URL}/services.json")
}

pub fn resolve_from_listing(
    listing: &str,
    service: &str,
    version: &ServiceVersion,
    os: Os,
    arch: Arch,
) -> Result<Artifact, ServiceError> {
    let parsed = parse_listing(listing)?;
    let platform = platform_token(os, arch);

    let present = parsed
        .services
        .get(service)
        .into_iter()
        .flat_map(|entry| entry.versions.iter())
        .any(|v| v.version == version.as_str() && v.platforms.iter().any(|p| p == &platform));

    if present {
        Ok(Artifact {
            service: service.to_owned(),
            version: version.clone(),
            url: artifact_url(service, version, os, arch),
        })
    } else {
        Err(ServiceError::VersionUnavailable {
            service: service.to_owned(),
            version: version.clone(),
        })
    }
}

#[must_use]
pub fn available_versions(listing: &str, service: &str, os: Os, arch: Arch) -> Vec<ServiceVersion> {
    let Ok(parsed) = parse_listing(listing) else {
        return Vec::new();
    };
    let platform = platform_token(os, arch);

    let mut out: Vec<ServiceVersion> = parsed
        .services
        .get(service)
        .into_iter()
        .flat_map(|entry| entry.versions.iter())
        .filter(|v| v.platforms.iter().any(|p| p == &platform))
        .filter_map(|v| v.version.parse::<ServiceVersion>().ok())
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn current_os_arch() -> Result<(Os, Arch), ServiceError> {
    let os = match std::env::consts::OS {
        "linux" => Os::Linux,
        "macos" => Os::Macos,
        other => {
            return Err(ServiceError::UnsupportedPlatform {
                detail: format!("no prebuilt services for OS {other:?}"),
            })
        }
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => Arch::X86_64,
        "aarch64" => Arch::Aarch64,
        other => {
            return Err(ServiceError::UnsupportedPlatform {
                detail: format!("no prebuilt services for architecture {other:?}"),
            })
        }
    };
    Ok((os, arch))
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
    use std::str::FromStr;

    const LISTING: &str = r#"{
      "schema": 1,
      "services": {
        "redis": { "versions": [
          { "version": "7.4.0", "platforms": ["linux-x86_64"] },
          { "version": "9.1.0", "platforms": ["linux-x86_64", "macos-aarch64"] }
        ] },
        "postgres": { "versions": [
          { "version": "17.10", "platforms": ["linux-x86_64"] }
        ] },
        "mysql": { "versions": [
          { "version": "8.4.9", "platforms": ["linux-x86_64", "macos-aarch64"] }
        ] }
      }
    }"#;

    fn v(s: &str) -> ServiceVersion {
        ServiceVersion::from_str(s).unwrap()
    }

    #[test]
    fn resolve_present_artifact_builds_url() {
        let a =
            resolve_from_listing(LISTING, "redis", &v("9.1.0"), Os::Linux, Arch::X86_64).unwrap();
        assert_eq!(
            a.url,
            format!("{SERVICES_BASE_URL}/redis-9.1.0-linux-x86_64.tar.gz")
        );
        assert_eq!(a.service, "redis");
    }

    #[test]
    fn resolve_missing_artifact_errors() {
        assert!(matches!(
            resolve_from_listing(LISTING, "redis", &v("8.0.0"), Os::Linux, Arch::X86_64),
            Err(ServiceError::VersionUnavailable { .. })
        ));
        assert!(matches!(
            resolve_from_listing(LISTING, "redis", &v("7.4.0"), Os::Macos, Arch::Aarch64),
            Err(ServiceError::VersionUnavailable { .. })
        ));
        assert!(matches!(
            resolve_from_listing(LISTING, "mariadb", &v("11.4"), Os::Linux, Arch::X86_64),
            Err(ServiceError::VersionUnavailable { .. })
        ));
    }

    #[test]
    fn available_versions_filters_by_service_and_platform() {
        let got = available_versions(LISTING, "redis", Os::Linux, Arch::X86_64);
        assert_eq!(got, vec![v("7.4.0"), v("9.1.0")]);

        let got = available_versions(LISTING, "redis", Os::Macos, Arch::Aarch64);
        assert_eq!(got, vec![v("9.1.0")]);

        let got = available_versions(LISTING, "mysql", Os::Macos, Arch::Aarch64);
        assert_eq!(got, vec![v("8.4.9")]);

        assert!(available_versions(LISTING, "postgres", Os::Macos, Arch::Aarch64).is_empty());
        assert!(available_versions(LISTING, "mariadb", Os::Linux, Arch::X86_64).is_empty());
    }

    #[test]
    fn available_versions_empty_or_malformed_listing() {
        assert!(available_versions("", "redis", Os::Linux, Arch::X86_64).is_empty());
        assert!(available_versions("not json", "redis", Os::Linux, Arch::X86_64).is_empty());
    }

    #[test]
    fn resolve_reports_parse_and_schema_errors() {
        assert!(matches!(
            resolve_from_listing("}{ bad", "redis", &v("9.1.0"), Os::Linux, Arch::X86_64),
            Err(ServiceError::ListingParse { .. })
        ));
        let future = r#"{ "schema": 2, "services": {} }"#;
        assert!(matches!(
            resolve_from_listing(future, "redis", &v("9.1.0"), Os::Linux, Arch::X86_64),
            Err(ServiceError::UnsupportedListingSchema {
                found: 2,
                supported: 1
            })
        ));
    }

    #[test]
    fn parses_the_real_published_listing_shape() {
        let real = r#"{"schema":1,"services":{"mysql":{"versions":[{"version":"8.4.9","platforms":["linux-aarch64","linux-x86_64","macos-aarch64"]}]},"postgres":{"versions":[{"version":"17.10","platforms":["linux-aarch64","linux-x86_64","macos-aarch64"]}]},"redis":{"versions":[{"version":"9.1.0","platforms":["linux-aarch64","linux-x86_64","macos-aarch64"]}]}}}"#;
        let a = resolve_from_listing(real, "redis", &v("9.1.0"), Os::Macos, Arch::Aarch64).unwrap();
        assert_eq!(
            a.url,
            format!("{SERVICES_BASE_URL}/redis-9.1.0-macos-aarch64.tar.gz")
        );
        assert_eq!(
            available_versions(real, "postgres", Os::Linux, Arch::Aarch64),
            vec![v("17.10")]
        );
    }
}
