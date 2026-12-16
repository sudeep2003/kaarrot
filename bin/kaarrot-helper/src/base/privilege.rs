#![cfg_attr(
    not(unix),
    allow(dead_code, reason = "the euid gate is only consulted on Unix")
)]

#[cfg(target_os = "linux")]
use std::fs;

#[must_use]
pub fn is_privileged() -> bool {
    effective_uid() == Some(0)
}

#[cfg(target_os = "linux")]
fn effective_uid() -> Option<u32> {
    let text = fs::read_to_string("/proc/self/status").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let mut fields = rest.split_whitespace();
            let _real = fields.next()?;
            let effective = fields.next()?;
            return effective.parse().ok();
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn effective_uid() -> Option<u32> {
    let out = std::process::Command::new("/usr/bin/id")
        .arg("-u")
        .env_clear()
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?;
    s.trim().parse().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn effective_uid() -> Option<u32> {
    None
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
    fn is_privileged_returns_a_bool() {
        let _ = is_privileged();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn effective_uid_parses_status_format() {
        assert!(effective_uid().is_some());
    }
}
