#[must_use]
pub fn pipe_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;{user_sid})(A;;GA;;;SY)")
}

#[cfg(windows)]
#[must_use]
pub fn current_user_sid() -> Option<String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let pid = sysinfo::get_current_pid().ok()?;
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
    );
    sys.process(pid)?.user_id().map(|uid| (**uid).to_string())
}

#[cfg(windows)]
pub fn pipe_security_descriptor(
) -> anyhow::Result<interprocess::os::windows::security_descriptor::SecurityDescriptor> {
    use anyhow::Context;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;

    let sid = current_user_sid().context("could not read the SID of the account running kaarrotd")?;
    let sddl = widestring::U16CString::from_str(pipe_sddl(&sid))
        .context("pipe security descriptor contains a NUL")?;
    SecurityDescriptor::deserialize(&sddl).context("could not build the pipe security descriptor")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn only_the_user_and_system_are_named() {
        let sddl = pipe_sddl("S-1-5-21-1-2-3-1001");
        assert_eq!(sddl, "D:P(A;;GA;;;S-1-5-21-1-2-3-1001)(A;;GA;;;SY)");
        assert!(!sddl.contains(";WD)") && !sddl.contains(";AN)"));
    }

    #[cfg(windows)]
    #[test]
    fn the_descriptor_windows_builds_grants_no_one_else() {
        use interprocess::os::windows::security_descriptor::AsSecurityDescriptorExt;
        const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;

        let sid = current_user_sid().expect("own SID");
        assert!(sid.starts_with("S-1-"), "got {sid}");
        let sd = pipe_security_descriptor().unwrap();
        let dacl = sd
            .serialize(DACL_SECURITY_INFORMATION, |s| s.to_string_lossy())
            .unwrap();
        assert!(dacl.contains(&sid) || dacl.matches("(A;").count() == 2, "{dacl}");
        assert!(dacl.contains(";SY)"), "{dacl}");
        assert!(!dacl.contains(";WD)") && !dacl.contains(";AN)"), "{dacl}");
    }
}
