#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[cfg(all(unix, feature = "base-e2e"))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::process::Command;

    use kaarrot_platform::PlatformDirs;

    const STUB_PHP: &str = "#!/bin/sh\n\
        printf 'phprc=%s\\n' \"$PHPRC\"\n\
        printf 'kaarrot_cover=%s\\n' \"$KAARROT_COVER\"\n\
        case \"$1\" in\n\
        --grandchild) exit 0 ;;\n\
        esac\n\
        printf 'args=%s\\n' \"$*\"\n\
        exec \"$0\" --grandchild\n";

    const STUB_PHP_PRINT_ONLY: &str = "#!/bin/sh\n\
        printf 'phprc=%s\\n' \"$PHPRC\"\n";

    const STUB_PHP_PATH_HOP: &str = "#!/bin/sh\n\
        printf 'phprc=%s\\n' \"$PHPRC\"\n\
        exec php8.4 --child\n";

    fn install_stub_php(dirs: &PlatformDirs, minor: &str, body: &str) {
        let php_bin_dir = dirs
            .data
            .join("php")
            .join(format!("php-{minor}"))
            .join("bin");
        fs::create_dir_all(&php_bin_dir).expect("mkdir php bin");
        let php_bin = php_bin_dir.join("php");
        fs::write(&php_bin, body).expect("write stub php");
        fs::set_permissions(&php_bin, fs::Permissions::from_mode(0o755)).expect("chmod +x");

        let ext_dir = dirs.data.join("php-ext").join(format!("php-{minor}"));
        fs::create_dir_all(&ext_dir).expect("mkdir php-ext");
        fs::write(ext_dir.join("pcov.so"), b"").expect("write stub pcov.so");
    }

    fn faked_php_8_4_layout() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).expect("mkdir home");
        let dirs = PlatformDirs::for_user(&home, 0);

        install_stub_php(&dirs, "8.4", STUB_PHP);

        let expected_phprc = dirs.data.join("php-ext").join("php-8.4").join("cover.ini");
        (tmp, home, expected_phprc)
    }

    fn run_in_home_with_env(
        program: &std::path::Path,
        args: &[&str],
        home: &std::path::Path,
        extra_env: &[(&str, &str)],
    ) -> std::process::Output {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .env_clear()
            .env("HOME", home)
            .env("XDG_DATA_HOME", home.join(".local").join("share"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join(".local").join("state"))
            .env("XDG_CACHE_HOME", home.join(".cache"));
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.output().expect("run kaarrot")
    }

    fn run_in_home(
        program: &std::path::Path,
        args: &[&str],
        home: &std::path::Path,
    ) -> std::process::Output {
        run_in_home_with_env(program, args, home, &[])
    }

    fn assert_cover_run(
        output: &std::process::Output,
        expected_phprc: &std::path::Path,
        expected_args: &str,
    ) {
        assert!(
            output.status.success(),
            "cover run failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let want_phprc = expected_phprc.to_str().expect("utf8 path");
        let phprc: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("phprc="))
            .collect();
        assert_eq!(
            phprc,
            vec![want_phprc, want_phprc],
            "PHPRC must be identical across the re-exec hop (top-level process and its grandchild)"
        );
        let cover: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("kaarrot_cover="))
            .collect();
        assert_eq!(
            cover,
            vec!["1", "1"],
            "the cover launcher must export KAARROT_COVER=1 into the PHP process tree"
        );
        let args: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("args="))
            .collect();
        assert_eq!(
            args,
            vec![expected_args],
            "forwarded args must reach PHP verbatim with no shim/subcommand name leaked"
        );
        assert!(expected_phprc.is_file(), "cover.ini must have been written");
    }

    fn faked_legacy_only_layout() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).expect("mkdir home");
        let dirs = PlatformDirs::for_user(&home, 0);
        let php_bin_dir = dirs.data.join("php").join("php-7.4").join("bin");
        fs::create_dir_all(&php_bin_dir).expect("mkdir php bin");
        let php_bin = php_bin_dir.join("php");
        fs::write(&php_bin, STUB_PHP).expect("write stub php");
        fs::set_permissions(&php_bin, fs::Permissions::from_mode(0o755)).expect("chmod +x");
        (tmp, home)
    }

    #[test]
    fn php74cover_errors_on_legacy() {
        let (tmp, home) = faked_legacy_only_layout();
        let cover_shim_bin = tmp.path().join("php7.4cover");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &cover_shim_bin).expect("symlink cover shim");

        let output = run_in_home(&cover_shim_bin, &["artisan", "test"], &home);
        assert!(!output.status.success(), "php7.4cover must fail on legacy");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("pcov") && stderr.contains("legacy"),
            "stderr should explain pcov/legacy, got: {stderr}"
        );
    }

    #[test]
    fn bare_php_errors_when_only_legacy_installed_but_versioned_shim_runs() {
        let (tmp, home) = faked_legacy_only_layout();

        let php_shim = tmp.path().join("php");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &php_shim).expect("symlink php shim");
        let bare = run_in_home(&php_shim, &["--version"], &home);
        assert!(
            !bare.status.success(),
            "bare php must not run a legacy interpreter"
        );
        let stderr = String::from_utf8_lossy(&bare.stderr);
        assert!(
            stderr.contains("supported") && stderr.contains("php7.4"),
            "stderr should steer to a supported version, got: {stderr}"
        );

        let php74_shim = tmp.path().join("php7.4");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &php74_shim).expect("symlink php7.4 shim");
        let versioned = run_in_home(&php74_shim, &["--version"], &home);
        assert!(
            versioned.status.success(),
            "php7.4 must still run the legacy interpreter: {}",
            String::from_utf8_lossy(&versioned.stderr)
        );
    }

    #[test]
    fn phprc_survives_a_re_exec_grandchild_hop() {
        let (tmp, home, expected_phprc) = faked_php_8_4_layout();

        let cover_shim_bin = tmp.path().join("php8.4cover");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &cover_shim_bin).expect("symlink cover shim");

        let output = run_in_home(&cover_shim_bin, &["artisan", "test", "--coverage"], &home);
        assert_cover_run(&output, &expected_phprc, "artisan test --coverage");
    }

    #[test]
    fn coverage_subcommand_enables_pcov_like_phpcover() {
        let (_tmp, home, expected_phprc) = faked_php_8_4_layout();

        let output = run_in_home(
            std::path::Path::new(env!("CARGO_BIN_EXE_kaarrot")),
            &["coverage", "artisan", "test", "--coverage"],
            &home,
        );
        assert_cover_run(&output, &expected_phprc, "artisan test --coverage");
    }

    fn phprc_lines(output: &std::process::Output) -> Vec<String> {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|l| l.strip_prefix("phprc=").map(str::to_owned))
            .collect()
    }

    #[test]
    fn plain_php_shim_derives_a_cover_ini_under_kaarrot_cover() {
        let (tmp, home, expected_phprc) = faked_php_8_4_layout();

        let php_shim = tmp.path().join("php");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &php_shim).expect("symlink php shim");

        let output = run_in_home_with_env(&php_shim, &["--version"], &home, &[("KAARROT_COVER", "1")]);
        assert!(
            output.status.success(),
            "plain php shim failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let want = expected_phprc.to_str().expect("utf8 path");
        assert_eq!(
            phprc_lines(&output),
            vec![want, want],
            "the plain shim must point PHPRC at the cover ini it derived"
        );
        let ini = fs::read_to_string(&expected_phprc).expect("read cover.ini");
        assert!(
            ini.contains("pcov.enabled = 1"),
            "cover ini must enable pcov, got: {ini}"
        );
    }

    #[test]
    fn path_hop_child_derives_the_cover_ini_for_its_own_version() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).expect("mkdir home");
        let dirs = PlatformDirs::for_user(&home, 0);

        install_stub_php(&dirs, "8.5", STUB_PHP_PATH_HOP);
        install_stub_php(&dirs, "8.4", STUB_PHP_PRINT_ONLY);

        let path_dir = tmp.path().join("path");
        fs::create_dir_all(&path_dir).expect("mkdir path dir");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), path_dir.join("php8.4")).expect("symlink php8.4 shim");

        let cover_shim_bin = tmp.path().join("php8.5cover");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &cover_shim_bin).expect("symlink cover shim");

        let path = format!("{}:/usr/bin:/bin", path_dir.display());
        let output = run_in_home_with_env(
            &cover_shim_bin,
            &["artisan", "test"],
            &home,
            &[("PATH", path.as_str())],
        );
        assert!(
            output.status.success(),
            "cross-version PATH hop failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let parent_ini = dirs.data.join("php-ext").join("php-8.5").join("cover.ini");
        let child_ini = dirs.data.join("php-ext").join("php-8.4").join("cover.ini");
        assert_eq!(
            phprc_lines(&output),
            vec![
                parent_ini.to_str().expect("utf8 path"),
                child_ini.to_str().expect("utf8 path"),
            ],
            "the child must use its own version's cover ini, not the parent's"
        );
    }

    #[test]
    fn kaarrot_cover_falls_back_with_a_notice_when_pcov_is_missing() {
        let (tmp, home, expected_phprc) = faked_php_8_4_layout();
        fs::remove_file(expected_phprc.with_file_name("pcov.so")).expect("remove stub pcov.so");

        let php_shim = tmp.path().join("php");
        symlink(env!("CARGO_BIN_EXE_kaarrot"), &php_shim).expect("symlink php shim");

        let output = run_in_home_with_env(&php_shim, &["--version"], &home, &[("KAARROT_COVER", "1")]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "the fallback must still run PHP, got: {stderr}"
        );
        let notices: Vec<&str> = stderr
            .lines()
            .filter(|l| l.contains("KAARROT_COVER"))
            .collect();
        assert_eq!(notices.len(), 1, "expected one notice line, got: {stderr}");
        assert!(
            notices[0].contains("pcov") && notices[0].contains("coverage"),
            "the notice must name pcov and coverage, got: {stderr}"
        );
        assert_eq!(
            phprc_lines(&output),
            vec!["", ""],
            "PHPRC must fall back to the normal CLI ini path"
        );
        assert!(
            !expected_phprc.exists(),
            "no cover ini may be written when pcov is missing"
        );
    }
}
