#![forbid(unsafe_code)]

mod base;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sha2::{Digest, Sha256};

const MAX_HOSTS_BYTES: u64 = 1024 * 1024;

const SHA256_HEX_LEN: usize = 64;

const WRITE_HOSTS_USAGE: &str = "usage: kaarrot-helper write-hosts --from <FILE> \
     --sha256 <64 hex digits> --expect-current <64 hex digits>";

const EX_USAGE: u8 = 64;
const EX_DATAERR: u8 = 65;
const EX_IOERR: u8 = 74;
const EX_TEMPFAIL: u8 = 75;
const EX_NOPERM: u8 = 77;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((verb, rest)) if verb == "write-hosts" => write_hosts(rest),
        Some((verb, rest)) if verb == "apply-hosts-request" => apply_hosts_request(rest),
        Some((verb, _)) if verb == "register-hosts-task" => register_hosts_task(),
        Some((verb, _)) if verb == "unregister-hosts-task" => unregister_hosts_task(),
        Some(_) => base::run(),
        None => {
            eprintln!("{WRITE_HOSTS_USAGE}");
            eprintln!("       kaarrot-helper <operation> --help");
            ExitCode::from(EX_USAGE)
        }
    }
}

fn write_hosts(args: &[String]) -> ExitCode {
    write_hosts_to(&hosts_path(), args)
}

fn write_hosts_to(dest: &Path, args: &[String]) -> ExitCode {
    let Some(from) = parse_flag(args, "--from").map(PathBuf::from) else {
        eprintln!("{WRITE_HOSTS_USAGE}");
        return ExitCode::from(EX_USAGE);
    };
    let Some(expected_digest) = parse_flag(args, "--sha256").and_then(normalize_sha256_hex) else {
        eprintln!(
            "kaarrot-helper: --sha256 must be given as exactly {SHA256_HEX_LEN} hexadecimal \
             digits — refusing a privileged write whose content nobody vouched for"
        );
        eprintln!("{WRITE_HOSTS_USAGE}");
        return ExitCode::from(EX_USAGE);
    };
    let Some(expected_current) =
        parse_flag(args, "--expect-current").and_then(normalize_sha256_hex)
    else {
        eprintln!(
            "kaarrot-helper: --expect-current must be given as exactly {SHA256_HEX_LEN} \
             hexadecimal digits — refusing to overwrite a hosts file the caller never read"
        );
        eprintln!("{WRITE_HOSTS_USAGE}");
        return ExitCode::from(EX_USAGE);
    };

    let meta = match std::fs::symlink_metadata(&from) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("kaarrot-helper: cannot stat source `{}`: {e}", from.display());
            return ExitCode::from(EX_DATAERR);
        }
    };
    if !meta.is_file() {
        eprintln!("kaarrot-helper: source is not a regular file");
        return ExitCode::from(EX_DATAERR);
    }
    if meta.len() > MAX_HOSTS_BYTES {
        eprintln!("kaarrot-helper: source is implausibly large for a hosts file");
        return ExitCode::from(EX_DATAERR);
    }

    let content = match read_capped(&from, MAX_HOSTS_BYTES) {
        Ok(Some(b)) => b,
        Ok(None) => {
            eprintln!("kaarrot-helper: source is implausibly large for a hosts file");
            return ExitCode::from(EX_DATAERR);
        }
        Err(e) => {
            eprintln!("kaarrot-helper: cannot read source: {e}");
            return ExitCode::from(EX_DATAERR);
        }
    };

    let actual_digest = sha256_hex(&content);
    if actual_digest != expected_digest {
        eprintln!(
            "kaarrot-helper: source does not match the digest the caller committed to \
             (expected {expected_digest}, read {actual_digest}) — it was replaced after being \
             staged; refusing the privileged write"
        );
        return ExitCode::from(EX_DATAERR);
    }

    let Ok(text) = std::str::from_utf8(&content) else {
        eprintln!("kaarrot-helper: source is not valid UTF-8 text");
        return ExitCode::from(EX_DATAERR);
    };
    if !is_plausible_hosts_text(text) {
        eprintln!("kaarrot-helper: source contains a NUL byte and cannot be a hosts file");
        return ExitCode::from(EX_DATAERR);
    }

    match read_capped(dest, MAX_HOSTS_BYTES) {
        Ok(Some(current)) if sha256_hex(&current) == expected_current => {}
        Ok(Some(_)) => {
            eprintln!(
                "kaarrot-helper: {} changed after it was read — refusing to overwrite that change",
                dest.display()
            );
            return ExitCode::from(EX_TEMPFAIL);
        }
        Ok(None) => {
            eprintln!(
                "kaarrot-helper: {} is implausibly large for a hosts file",
                dest.display()
            );
            return ExitCode::from(EX_DATAERR);
        }
        Err(e) => {
            eprintln!("kaarrot-helper: cannot read {}: {e}", dest.display());
            return ExitCode::from(EX_IOERR);
        }
    }

    match std::fs::write(dest, &content) {
        Ok(()) => {
            eprintln!(
                "kaarrot-helper: wrote {} bytes to {}",
                content.len(),
                dest.display()
            );
            ExitCode::SUCCESS
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!(
                "kaarrot-helper: permission denied writing {} — not elevated?",
                dest.display()
            );
            ExitCode::from(EX_NOPERM)
        }
        Err(e) => {
            eprintln!("kaarrot-helper: write failed: {e}");
            ExitCode::from(EX_IOERR)
        }
    }
}

fn hosts_path() -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        PathBuf::from(root).join(r"System32\drivers\etc\hosts")
    } else {
        PathBuf::from("/etc/hosts")
    }
}

fn parse_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().map(String::as_str);
        }
    }
    None
}

fn read_capped(path: &Path, cap: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read as _;

    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)?;
    Ok((buf.len() as u64 <= cap).then_some(buf))
}

fn normalize_sha256_hex(value: &str) -> Option<String> {
    let value = value.trim();
    (value.len() == SHA256_HEX_LEN && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn is_plausible_hosts_text(text: &str) -> bool {
    !text.contains('\0')
}

const APPLY_USAGE: &str = "usage: kaarrot-helper apply-hosts-request --from <FILE>";

const MAX_REQUESTED_NAMES: usize = 1000;

const MAX_REQUEST_BYTES: u64 = 256 * 1024;

const LOCAL_TLD: &str = ".test";

const MANAGED_MARKER: &str = "# kaarrot";

fn apply_hosts_request(args: &[String]) -> ExitCode {
    apply_hosts_request_to(&hosts_path(), args)
}

fn apply_hosts_request_to(dest: &Path, args: &[String]) -> ExitCode {
    let Some(from) = parse_flag(args, "--from").map(PathBuf::from) else {
        eprintln!("{APPLY_USAGE}");
        return ExitCode::from(EX_USAGE);
    };
    let request = match std::fs::symlink_metadata(&from) {
        Ok(meta) if meta.is_file() => match read_capped(&from, MAX_REQUEST_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                eprintln!("kaarrot-helper: the request is implausibly large");
                return ExitCode::from(EX_DATAERR);
            }
            Err(e) => {
                eprintln!("kaarrot-helper: cannot read the request: {e}");
                return ExitCode::from(EX_DATAERR);
            }
        },
        Ok(_) => {
            eprintln!("kaarrot-helper: the request is not a regular file");
            return ExitCode::from(EX_DATAERR);
        }
        Err(e) => {
            eprintln!("kaarrot-helper: cannot stat the request `{}`: {e}", from.display());
            return ExitCode::from(EX_DATAERR);
        }
    };
    let names = match std::str::from_utf8(&request)
        .map_err(|_| "the request is not UTF-8 text".to_owned())
        .and_then(parse_request)
    {
        Ok(names) => names,
        Err(reason) => {
            eprintln!("kaarrot-helper: refusing the request: {reason}");
            return ExitCode::from(EX_DATAERR);
        }
    };

    let current = match read_capped(dest, MAX_HOSTS_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            eprintln!("kaarrot-helper: {} is implausibly large for a hosts file", dest.display());
            return ExitCode::from(EX_DATAERR);
        }
        Err(e) => {
            eprintln!("kaarrot-helper: cannot read {}: {e}", dest.display());
            return ExitCode::from(EX_IOERR);
        }
    };
    let Ok(current) = std::str::from_utf8(&current) else {
        eprintln!("kaarrot-helper: {} is not UTF-8 text; leaving it alone", dest.display());
        return ExitCode::from(EX_DATAERR);
    };

    let next = with_managed_names(current, &names);
    if next == current {
        return ExitCode::SUCCESS;
    }
    match std::fs::write(dest, next.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("kaarrot-helper: permission denied writing {} — not elevated?", dest.display());
            ExitCode::from(EX_NOPERM)
        }
        Err(e) => {
            eprintln!("kaarrot-helper: write failed: {e}");
            ExitCode::from(EX_IOERR)
        }
    }
}

fn parse_request(text: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !is_local_hostname(line) {
            return Err(format!("`{}` is not a {LOCAL_TLD} hostname", line.escape_default()));
        }
        if !names.iter().any(|n| n == line) {
            names.push(line.to_owned());
        }
        if names.len() > MAX_REQUESTED_NAMES {
            return Err(format!("more than {MAX_REQUESTED_NAMES} names"));
        }
    }
    Ok(names)
}

fn is_local_hostname(name: &str) -> bool {
    name.len() <= 253
        && name.len() > LOCAL_TLD.len()
        && name.ends_with(LOCAL_TLD)
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn with_managed_names(current: &str, names: &[String]) -> String {
    let newline = if current.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = current
        .lines()
        .filter(|line| !is_managed_line(line))
        .map(str::to_owned)
        .collect();
    lines.extend(names.iter().map(|name| format!("127.0.0.1\t{name}\t{MANAGED_MARKER}")));
    let mut out = lines.join(newline);
    out.push_str(newline);
    out
}

const BUNDLE_IDENTIFIER: &str = "com.kaarrot.app";

fn hosts_task_name(user: &str) -> String {
    format!(r"\Kaarrot\Hosts entries ({user})")
}

fn register_hosts_task() -> ExitCode {
    let (Ok(user), Ok(local)) = (std::env::var("USERNAME"), std::env::var("LOCALAPPDATA")) else {
        eprintln!("kaarrot-helper: USERNAME or LOCALAPPDATA is not set");
        return ExitCode::from(EX_DATAERR);
    };
    let Some(sid) = current_user_sid() else {
        eprintln!("kaarrot-helper: could not tell which account is installing");
        return ExitCode::from(EX_DATAERR);
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("kaarrot-helper: cannot locate itself: {e}");
            return ExitCode::from(EX_IOERR);
        }
    };
    let request = PathBuf::from(local).join(BUNDLE_IDENTIFIER).join("hosts-request.txt");
    let xml = hosts_task_xml(&exe, &request, &sid);

    let file = std::env::temp_dir().join(format!("kaarrot-hosts-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    if let Err(e) = std::fs::write(&file, bytes) {
        eprintln!("kaarrot-helper: cannot stage the task definition: {e}");
        return ExitCode::from(EX_IOERR);
    }
    let name = hosts_task_name(&user);
    let file_arg = file.display().to_string();
    let status = run_schtasks(&["/Create", "/TN", &name, "/XML", &file_arg, "/F"]);
    let _ = std::fs::remove_file(&file);
    status
}

fn unregister_hosts_task() -> ExitCode {
    let Ok(user) = std::env::var("USERNAME") else {
        eprintln!("kaarrot-helper: USERNAME is not set");
        return ExitCode::from(EX_DATAERR);
    };
    let name = hosts_task_name(&user);
    let _ = run_schtasks(&["/Delete", "/TN", &name, "/F"]);
    ExitCode::SUCCESS
}

fn run_schtasks(args: &[&str]) -> ExitCode {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    match std::process::Command::new(PathBuf::from(root).join(r"System32\schtasks.exe"))
        .args(args)
        .status()
    {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            eprintln!("kaarrot-helper: schtasks failed ({status})");
            ExitCode::from(EX_IOERR)
        }
        Err(e) => {
            eprintln!("kaarrot-helper: cannot run schtasks: {e}");
            ExitCode::from(EX_IOERR)
        }
    }
}

fn current_user_sid() -> Option<String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let output = std::process::Command::new(PathBuf::from(root).join(r"System32\whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .ok()?;
    parse_whoami_sid(&String::from_utf8_lossy(&output.stdout))
}

fn parse_whoami_sid(output: &str) -> Option<String> {
    let sid = output.trim().rsplit(',').next()?.trim().trim_matches('"');
    (sid.starts_with("S-1-") && sid.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'S'))
        .then(|| sid.to_owned())
}

fn hosts_task_xml(exe: &Path, request: &Path, sid: &str) -> String {
    let exe = xml_escape(&exe.display().to_string());
    let request = xml_escape(&request.display().to_string());
    let sid = xml_escape(sid);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Lets Kaarrot add and remove its own .test entries in the hosts file without an administrator prompt. Runs only when Kaarrot asks.</Description>
    <SecurityDescriptor>D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;{sid})</SecurityDescriptor>
  </RegistrationInfo>
  <Principals>
    <Principal id="System">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <ExecutionTimeLimit>PT1M</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="System">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>apply-hosts-request --from "{request}"</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn is_managed_line(line: &str) -> bool {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    matches!(tokens.as_slice(), [address, _name, marker @ ..]
        if *address == "127.0.0.1" && marker.join(" ") == MANAGED_MARKER)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::{
        is_plausible_hosts_text, normalize_sha256_hex, parse_flag, read_capped, sha256_hex,
        write_hosts_to, ExitCode, EX_TEMPFAIL, EX_USAGE,
    };

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| (*p).to_owned()).collect()
    }

    fn staged(current: &[u8], next: &[u8]) -> (tempfile::TempDir, std::path::PathBuf, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("hosts");
        let from = dir.path().join("staged.txt");
        std::fs::write(&dest, current).unwrap();
        std::fs::write(&from, next).unwrap();
        let args = argv(&[
            "--from",
            from.to_str().unwrap(),
            "--sha256",
            &sha256_hex(next),
            "--expect-current",
            &sha256_hex(current),
        ]);
        (dir, dest, args)
    }

    #[test]
    fn an_unchanged_hosts_file_is_replaced() {
        let (_dir, dest, args) = staged(b"127.0.0.1 a.test\n", b"127.0.0.1 a.test\n127.0.0.1 b.test\n");
        assert_eq!(write_hosts_to(&dest, &args), ExitCode::SUCCESS);
        assert_eq!(std::fs::read(&dest).unwrap(), b"127.0.0.1 a.test\n127.0.0.1 b.test\n");
    }

    #[test]
    fn a_hosts_file_changed_since_it_was_read_is_left_alone() {
        let (_dir, dest, args) = staged(b"127.0.0.1 a.test\n", b"127.0.0.1 a.test\n127.0.0.1 b.test\n");
        std::fs::write(&dest, b"127.0.0.1 a.test\n10.0.0.5 added-meanwhile\n").unwrap();

        assert_eq!(write_hosts_to(&dest, &args), ExitCode::from(EX_TEMPFAIL));
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"127.0.0.1 a.test\n10.0.0.5 added-meanwhile\n",
            "the change made in the meantime is still there"
        );
    }

    #[test]
    fn a_write_that_does_not_say_what_it_read_is_refused() {
        let (_dir, dest, mut args) = staged(b"127.0.0.1 a.test\n", b"127.0.0.1 b.test\n");
        args.truncate(4);
        assert_eq!(write_hosts_to(&dest, &args), ExitCode::from(EX_USAGE));
        assert_eq!(std::fs::read(&dest).unwrap(), b"127.0.0.1 a.test\n");
    }

    #[test]
    fn a_read_stops_at_the_cap_instead_of_taking_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("staged.txt");

        std::fs::write(&path, b"127.0.0.1 my-site.test\n").unwrap();
        assert_eq!(
            read_capped(&path, 64).unwrap().as_deref(),
            Some(&b"127.0.0.1 my-site.test\n"[..]),
            "a file inside the cap is returned whole"
        );

        std::fs::write(&path, vec![b'#'; 4096]).unwrap();
        assert!(
            read_capped(&path, 4096).unwrap().is_some(),
            "exactly at the cap is still acceptable"
        );
        assert!(
            read_capped(&path, 4095).unwrap().is_none(),
            "one byte over the cap must be refused, not truncated and used"
        );

        assert!(
            read_capped(&dir.path().join("absent.txt"), 64).is_err(),
            "a missing source is an error, not an empty read"
        );
    }

    #[test]
    fn sha256_hex_matches_the_published_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(
            sha256_hex(b"127.0.0.1 a.test\n"),
            sha256_hex(b"127.0.0.1 b.test\n"),
            "a hash that ignored its input would pass every other assertion here"
        );
    }

    #[test]
    fn a_swapped_payload_does_not_match_the_committed_digest() {
        let staged = b"127.0.0.1 my-site.test\n";
        let swapped = b"127.0.0.1 my-site.test\n127.0.0.1 login.bank.example\n";
        let committed = normalize_sha256_hex(&sha256_hex(staged)).unwrap();
        assert_eq!(sha256_hex(staged), committed, "the honest case still passes");
        assert_ne!(sha256_hex(swapped), committed);
    }

    #[test]
    fn a_digest_must_be_sixty_four_hex_digits() {
        let good = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(normalize_sha256_hex(good).as_deref(), Some(good));
        assert_eq!(
            normalize_sha256_hex(&format!("  {}\n", good.to_uppercase())).as_deref(),
            Some(good),
            "hex case is not part of the digest and stray whitespace is not either"
        );
        for bad in [
            "",
            "   ",
            "not-a-hash",
            &"a".repeat(63),
            &"a".repeat(65),
            &format!("{}z", "a".repeat(63)),
            &format!("{} {}", &good[..32], &good[32..]),
        ] {
            assert!(
                normalize_sha256_hex(bad).is_none(),
                "{bad:?} must be refused, not normalised"
            );
        }
    }

    #[test]
    fn an_absent_or_valueless_digest_flag_is_none() {
        assert_eq!(parse_flag(&argv(&["--from", "x.txt"]), "--sha256"), None);
        assert_eq!(
            parse_flag(&argv(&["--from", "x.txt", "--sha256"]), "--sha256"),
            None,
            "a trailing flag has no value to take"
        );
        for args in [
            argv(&["--from", "x.txt"]),
            argv(&["--from", "x.txt", "--sha256"]),
            argv(&["--from", "x.txt", "--sha256", ""]),
        ] {
            assert!(parse_flag(&args, "--sha256")
                .and_then(normalize_sha256_hex)
                .is_none());
        }
    }

    #[test]
    fn only_a_nul_byte_makes_content_implausible() {
        assert!(is_plausible_hosts_text(""));
        assert!(is_plausible_hosts_text(
            "# Kaarrot managed\r\n127.0.0.1\tmy-site.test\n::1 my-site.test\n"
        ));
        assert!(
            !is_plausible_hosts_text("127.0.0.1 my-site.test\0\n"),
            "a NUL truncates the line for any C consumer of the hosts file"
        );
        assert!(
            is_plausible_hosts_text("127.0.0.1 a.test\n\u{1a}"),
            "a DOS end-of-text marker is odd, not invalid — refusing it would \
             break name resolution for whoever has one"
        );
        assert!(
            is_plausible_hosts_text("127.0.0.1 a.test\u{c}\n"),
            "nor is a form feed our business to reject"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod apply_tests {
    use super::{
        apply_hosts_request_to, is_local_hostname, parse_request, with_managed_names, ExitCode,
        EX_DATAERR, EX_USAGE, MAX_REQUESTED_NAMES,
    };

    #[test]
    fn only_lowercase_local_hostnames_are_accepted() {
        for good in ["shop.test", "www.shop.test", "a1-b2.test", "x.y.z.test"] {
            assert!(is_local_hostname(good), "{good}");
        }
        let long_label = format!("{}.test", "a".repeat(64));
        for bad in [
            "test", ".test", "shop.com", "evil.test.com", "Shop.test", "a..test", "-a.test",
            "a-.test", "a b.test", "a\tb.test", "../x.test", "127.0.0.1", "shöp.test",
            "*.shop.test", long_label.as_str(),
        ] {
            assert!(!is_local_hostname(bad), "{bad:?} should be refused");
        }
    }

    #[test]
    fn one_bad_name_refuses_the_whole_request() {
        assert_eq!(
            parse_request("shop.test\n\n  blog.test  \nshop.test\n").unwrap(),
            vec!["shop.test".to_owned(), "blog.test".to_owned()]
        );
        let err = parse_request("shop.test\nexample.com\n").unwrap_err();
        assert!(err.contains("example.com"), "{err}");
        let too_many: String = (0..=MAX_REQUESTED_NAMES).map(|i| format!("s{i}.test\n")).collect();
        assert!(parse_request(&too_many).unwrap_err().contains("more than"));
    }

    #[test]
    fn only_managed_lines_are_replaced() {
        let current = "# Copyright (c) Microsoft Corp.\r\n127.0.0.1\tlocalhost\r\n\
                       127.0.0.1\tshop.test\r\n# kaarrot sites below\r\n\
                       10.0.0.5\tnas.test\t# kaarrot\r\n127.0.0.1\told.test\t# kaarrot\r\n";
        let next = with_managed_names(current, &["shop.test".to_owned(), "blog.test".to_owned()]);
        assert_eq!(
            next,
            "# Copyright (c) Microsoft Corp.\r\n127.0.0.1\tlocalhost\r\n\
             127.0.0.1\tshop.test\r\n# kaarrot sites below\r\n\
             10.0.0.5\tnas.test\t# kaarrot\r\n\
             127.0.0.1\tshop.test\t# kaarrot\r\n127.0.0.1\tblog.test\t# kaarrot\r\n"
        );
        let none = with_managed_names(current, &[]);
        assert!(!none.contains("old.test") && none.contains("nas.test\t# kaarrot"));
    }

    fn run(hosts: &str, request: &str) -> (ExitCode, String) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("hosts");
        let from = dir.path().join("request.txt");
        std::fs::write(&dest, hosts).unwrap();
        std::fs::write(&from, request).unwrap();
        let args = vec!["--from".to_owned(), from.display().to_string()];
        let code = apply_hosts_request_to(&dest, &args);
        (code, std::fs::read_to_string(&dest).unwrap())
    }

    #[test]
    fn a_valid_request_is_applied_and_a_hostile_one_changes_nothing() {
        let hosts = "127.0.0.1\tlocalhost\n127.0.0.1\told.test\t# kaarrot\n";
        let (code, after) = run(hosts, "shop.test\n");
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(after, "127.0.0.1\tlocalhost\n127.0.0.1\tshop.test\t# kaarrot\n");

        for hostile in ["evil.com\n", "shop.test\n0.0.0.0 bank.com\n", "\0.test\n"] {
            let (code, after) = run(hosts, hostile);
            assert_eq!(code, ExitCode::from(EX_DATAERR), "{hostile:?}");
            assert_eq!(after, hosts, "a refused request touched the file");
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(apply_hosts_request_to(&dir.path().join("hosts"), &[]), ExitCode::from(EX_USAGE));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod task_tests {
    use super::{hosts_task_name, hosts_task_xml, parse_whoami_sid, xml_escape};
    use std::path::Path;

    #[test]
    fn the_sid_is_read_from_whoami_and_nothing_else_passes_for_one() {
        assert_eq!(
            parse_whoami_sid(r#""laptop\alice","S-1-5-21-1004336348-1177238915-682003330-1001""#),
            Some("S-1-5-21-1004336348-1177238915-682003330-1001".to_owned())
        );
        for bad in ["", "\"a\",\"\"", "\"a\",\"S-1-5-21-1;(A;;FA;;;WD)\"", "\"a\",\"WD\""] {
            assert_eq!(parse_whoami_sid(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_task_runs_only_the_narrow_command_and_only_the_user_may_start_it() {
        let xml = hosts_task_xml(
            Path::new(r"C:\Program Files\Kaarrot\kaarrot-helper.exe"),
            Path::new(r"C:\Users\A&B\AppData\Local\com.kaarrot.app\hosts-request.txt"),
            "S-1-5-21-1-2-3-1001",
        );
        assert!(xml.contains(r"<Command>C:\Program Files\Kaarrot\kaarrot-helper.exe</Command>"));
        assert!(xml.contains(
            r#"<Arguments>apply-hosts-request --from "C:\Users\A&amp;B\AppData\Local\com.kaarrot.app\hosts-request.txt"</Arguments>"#
        ));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"), "runs as SYSTEM");
        assert!(xml.contains(
            "<SecurityDescriptor>D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;S-1-5-21-1-2-3-1001)</SecurityDescriptor>"
        ));
        assert!(!xml.contains("<Triggers>"), "on demand only");
        assert_eq!(xml_escape(r#"<a href="x">&'"#), "&lt;a href=&quot;x&quot;&gt;&amp;&apos;");
        assert_eq!(hosts_task_name("alice"), r"\Kaarrot\Hosts entries (alice)");
    }
}
