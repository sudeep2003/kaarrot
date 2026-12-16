pub use kaarrot_core::{ArchiveKind, BinarySpec};

#[must_use]
pub(crate) fn is_pinned_sha256(value: &str) -> bool {
    let value = value.trim();
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[must_use]
pub(crate) fn is_downloadable_url(url: &str) -> bool {
    url.starts_with("https://")
}

pub fn available_binaries() -> Vec<BinarySpec> {
    #[cfg(target_os = "windows")]
    {
        vec![
            BinarySpec {
                name: "apache".into(),
                version: "2.4.72".into(),
                url: "https://www.apachelounge.com/download/VS18/binaries/httpd-2.4.72-261209-Win64-VS18.zip".into(),
                sha256: Some("12940ba85884332b3cbf6c0e3b03dd74819087df6bc42032b4105b7d847c61a2".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "mysql".into(),
                version: "8.4.11".into(),
                url: "https://dev.mysql.com/get/Downloads/MySQL-8.4/mysql-8.4.11-winx64.zip".into(),
                sha256: Some("a492371d687d2bab088b0062581144a0044b8964baefdf4faa579292b423d25c".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "mariadb".into(),
                version: "11.8.9".into(),
                url: "https://archive.mariadb.org/mariadb-11.8.9/winx64-packages/mariadb-11.8.9-winx64.zip".into(),
                sha256: Some("830c46727d9278eae212ae3eca44eeb9e71b2a68704e95f344a64fba7b1963f5".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "postgres".into(),
                version: "18.6".into(),
                url: "https://get.enterprisedb.com/postgresql/postgresql-18.6-5-windows-x64-binaries.zip".into(),
                sha256: Some("e2246ba91d22345bc3d017586c09ede52d9df180b1eeb480f050445f1cad84e2".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "php-8.5".into(),
                version: "8.5.11".into(),
                url: "https://downloads.php.net/~windows/releases/archives/php-8.5.11-nts-Win32-vs17-x64.zip".into(),
                sha256: Some("0ea96e0d2b9b737a6036f05cf4e95c49313faa6d0f27bd97edb2742503f0c043".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "php-8.4".into(),
                version: "8.4.26".into(),
                url: "https://downloads.php.net/~windows/releases/archives/php-8.4.26-nts-Win32-vs17-x64.zip".into(),
                sha256: Some("da68394f9193b7f6b89d0c76861a4034ae10efee7fd55a7255d8118c2acf70d7".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "php-8.3".into(),
                version: "8.3.35".into(),
                url: "https://downloads.php.net/~windows/releases/archives/php-8.3.35-nts-Win32-vs16-x64.zip".into(),
                sha256: Some("25a8e2ac9ff30f1d768d1447c09a600617fa6e6082729f6e95f008b59c91fe45".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "php-8.2".into(),
                version: "8.2.34".into(),
                url: "https://downloads.php.net/~windows/releases/archives/php-8.2.34-nts-Win32-vs16-x64.zip".into(),
                sha256: Some("03249b5c9414c6dbe30276f4a7598bd9d2a7417ee81f709b06b99e9c4a2aff4f".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "node-24".into(),
                version: "24.21.0".into(),
                url: "https://nodejs.org/dist/v24.21.0/node-v24.21.0-win-x64.zip".into(),
                sha256: Some("158f7685b44de51f6c0df1d153526cbcd3e1bc739a8dfc607721cef75de9e541".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "node-22".into(),
                version: "22.23.3".into(),
                url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-win-x64.zip".into(),
                sha256: Some("2b0ff57b049cda1bbcea2240eec20467018713c1efe1f7360c2681859b90ed71".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "bun".into(),
                version: "1.4.2".into(),
                url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.2/bun-windows-x64.zip".into(),
                sha256: Some("ce4c17497b2f29712a99d3d53f028de28cd42e3bacb8589599e7f000e49b6405".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "redis".into(),
                version: "8.10.2".into(),
                url: "https://github.com/redis-windows/redis-windows/releases/download/8.10.2/Redis-8.10.2-Windows-x64-msys2.zip".into(),
                sha256: Some("7c8cebd50347eaa1d9e784da842ed47a4f33394637835531d6614777b950ee85".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "nginx".into(),
                version: "1.28.3".into(),
                url: "https://nginx.org/download/nginx-1.28.3.zip".into(),
                sha256: Some("aad7bf75d669ece7671688bfdf35f1093d6a30d2e62469405f4d55d8d82d5fd3".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "cloudflared".into(),
                version: "2026.10.1".into(),
                url: "https://github.com/cloudflare/cloudflared/releases/download/2026.10.1/cloudflared-windows-amd64.exe".into(),
                sha256: Some("4d2490e74082c5d48dbfedaf92576fa5bd1702379ab88eb7faa0cfbe8dc891b6".into()),
                archive: ArchiveKind::Raw,
            },
            BinarySpec {
                name: "ngrok".into(),
                version: "3.39.11".into(),
                url: "https://bin.equinox.io/a/P2eJimSQ97/ngrok-v3-3.39.11-windows-amd64.zip".into(),
                sha256: Some("699bbf1932ec43a573b764bd03e6568efa2c4e45955eb3cc2089c19bb4be4464".into()),
                archive: ArchiveKind::Zip,
            },
            BinarySpec {
                name: "phpmyadmin".into(),
                version: "5.2.3".into(),
                url: "https://files.phpmyadmin.net/phpMyAdmin/5.2.3/phpMyAdmin-5.2.3-english.zip".into(),
                sha256: Some("a59e54436489a9676edc0a8b2294ade4092bdad1c25919f857b20ec96b944920".into()),
                archive: ArchiveKind::Zip,
            },
        ]
    }

    #[cfg(target_os = "macos")]
    {
        vec![
        ]
    }

    #[cfg(target_os = "linux")]
    {
        vec![
        ]
    }
}

#[must_use]
pub fn skipped_members(name: &str) -> &'static [&'static str] {
    match name {
        "postgres" => &["pgsql/pgAdmin 4/", "pgsql/StackBuilder/", "pgsql/doc/"],
        _ => &[],
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::{available_binaries, is_downloadable_url, is_pinned_sha256, skipped_members};

    #[test]
    fn postgres_skips_only_the_bundled_extras() {
        let skip = skipped_members("postgres");
        for kept in [
            "pgsql/bin/postgres.exe",
            "pgsql/bin/psql.exe",
            "pgsql/lib/plpgsql.dll",
            "pgsql/share/timezonesets/Default",
        ] {
            assert!(!skip.iter().any(|p| kept.starts_with(p)), "{kept} would be skipped");
        }
        assert!(skip.iter().any(|p| "pgsql/pgAdmin 4/runtime/psql.exe".starts_with(p)));
        assert!(skipped_members("mysql").is_empty());
        assert!(skipped_members("mariadb").is_empty());
    }

    #[test]
    fn rejects_blank_truncated_and_non_hex_pins() {
        assert!(is_pinned_sha256(
            "  a6b7de9fdccb28456f5b1f884920fe0b2425aadfca25c63ae1c0969d43bb355b\n"
        ));
        assert!(!is_pinned_sha256(""), "an absent pin is not a pin");
        assert!(!is_pinned_sha256("   \t "), "whitespace is not a pin");
        assert!(!is_pinned_sha256(&"a".repeat(63)), "63 digits is truncated");
        assert!(!is_pinned_sha256(&"a".repeat(65)), "65 digits is not a SHA-256");
        assert!(
            !is_pinned_sha256(&format!("{}z", "a".repeat(63))),
            "`z` is not a hex digit"
        );
    }

    #[test]
    fn every_offered_binary_is_pinned_and_https() {
        let all = available_binaries();
        assert!(
            !all.is_empty(),
            "this platform's registry arm is empty — nothing can be installed"
        );
        for spec in &all {
            let pin = spec.sha256.as_deref().unwrap_or_else(|| {
                panic!("registry entry `{}` has no sha256 — pin it", spec.name)
            });
            assert!(
                is_pinned_sha256(pin),
                "registry entry `{}` has an unusable sha256 {pin:?} — expected 64 hex digits",
                spec.name
            );
            assert!(
                is_downloadable_url(&spec.url),
                "registry entry `{}` is not served over https://: {}",
                spec.name,
                spec.url
            );
        }
    }

    #[test]
    fn every_platform_arm_is_pinned_and_https() {
        let marker = concat!("#[cfg", "(test)]");
        let source = include_str!("registry.rs");
        let data = source.split(marker).next().unwrap();

        fn quoted(line: &str) -> Option<&str> {
            let (_, rest) = line.split_once('"')?;
            let (value, _) = rest.split_once('"')?;
            Some(value)
        }

        let (mut names, mut urls, mut pins) = (0usize, 0usize, 0usize);
        for raw in data.lines() {
            let line = raw.trim();
            if line.starts_with("name:") {
                names += 1;
            } else if let Some(rest) = line.strip_prefix("url:") {
                urls += 1;
                let url = quoted(rest)
                    .unwrap_or_else(|| panic!("registry URL line has no quoted value: {line}"));
                assert!(is_downloadable_url(url), "registry URL is not https://: {url}");
            } else if let Some(rest) = line.strip_prefix("sha256:") {
                pins += 1;
                let pin = quoted(rest).unwrap_or_else(|| {
                    panic!(
                        "registry entry has no SHA-256 pin ({line}) — every entry must be \
                         pinned; the installer refuses an unpinned download"
                    )
                });
                assert!(
                    is_pinned_sha256(pin),
                    "registry SHA-256 is not 64 hex digits: {pin:?}"
                );
            }
        }

        assert_eq!(names, urls, "every entry needs exactly one url");
        assert_eq!(names, pins, "every entry needs exactly one sha256");
        assert!(
            names >= 16,
            "scanned only {names} entries across all platform arms — the registry was \
             reformatted and this guard no longer sees it; fix the scan before trusting it"
        );
    }
}
