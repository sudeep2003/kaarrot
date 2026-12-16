use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataFolderPrivacy {
    InsideProfile,
    AlreadyPrivate,
    MadePrivate,
}

pub fn system_dirs() -> Vec<PathBuf> {
    ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(std::env::var_os)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .collect()
}

pub fn ensure_private(
    data: &Path,
    profile: &Path,
    user_sid: &str,
    system_dirs: &[PathBuf],
) -> Result<DataFolderPrivacy, String> {
    let data_key = path_key(data);
    if within(&data_key, &path_key(profile)) {
        return Ok(DataFolderPrivacy::InsideProfile);
    }
    if is_drive_root(&data_key)
        || within(&path_key(profile), &data_key)
        || system_dirs.iter().any(|dir| overlaps(&data_key, &path_key(dir)))
    {
        return Err(format!(
            "{} is shared by other accounts (a drive root, a folder holding user profiles, or a \
             system folder), so its permissions are left alone — keep Kaarrot's data in a folder \
             of its own",
            data.display()
        ));
    }
    if !is_sid(user_sid) {
        return Err(format!("`{user_sid}` is not an account SID"));
    }
    imp::apply(data, user_sid)
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::path::Path;

    use super::{has_inherited_entries, DataFolderPrivacy};

    const SYSTEM_SID: &str = "S-1-5-18";
    const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

    pub(super) fn apply(data: &Path, user_sid: &str) -> Result<DataFolderPrivacy, String> {
        std::fs::create_dir_all(data)
            .map_err(|e| format!("could not create {}: {e}", data.display()))?;
        if !has_inherited_entries(&icacls(&[data.as_os_str()])?) {
            return Ok(DataFolderPrivacy::AlreadyPrivate);
        }
        let grants = [
            format!("*{user_sid}:(OI)(CI)F"),
            format!("*{SYSTEM_SID}:(OI)(CI)F"),
            format!("*{ADMINISTRATORS_SID}:(OI)(CI)F"),
        ];
        let mut grant_args: Vec<&OsStr> = vec![data.as_os_str(), OsStr::new("/grant:r")];
        grant_args.extend(grants.iter().map(OsStr::new));
        grant_args.push(OsStr::new("/Q"));
        icacls(&grant_args)?;
        icacls(&[data.as_os_str(), OsStr::new("/inheritance:r"), OsStr::new("/Q")])?;
        Ok(DataFolderPrivacy::MadePrivate)
    }

    fn icacls(args: &[&OsStr]) -> Result<String, String> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), std::path::PathBuf::from);
        let output = std::process::Command::new(root.join(r"System32\icacls.exe"))
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("could not run icacls: {e}"))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("icacls failed: {} {}", err.trim(), text.trim()));
        }
        Ok(text)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::DataFolderPrivacy;

    pub(super) fn apply(_data: &Path, _user_sid: &str) -> Result<DataFolderPrivacy, String> {
        Ok(DataFolderPrivacy::AlreadyPrivate)
    }
}

fn has_inherited_entries(icacls_output: &str) -> bool {
    icacls_output
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .any(|line| line.contains("(I)"))
}

fn is_sid(value: &str) -> bool {
    value.starts_with("S-1-")
        && value.len() > 4
        && value.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
}

fn path_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    absolute
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn within(child: &str, parent: &str) -> bool {
    child == parent
        || child
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('\\'))
}

fn overlaps(a: &str, b: &str) -> bool {
    within(a, b) || within(b, a)
}

fn is_drive_root(key: &str) -> bool {
    (key.len() == 2 && key.ends_with(':'))
        || key
            .strip_prefix(r"\\")
            .is_some_and(|rest| rest.split('\\').filter(|p| !p.is_empty()).count() <= 2)
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn inherited_entries_are_read_from_the_folders_own_lines() {
        let before = "acltest BUILTIN\\Administrators:(I)(F)\n        NT AUTHORITY\\Authenticated Users:(I)(M)\n\nSuccessfully processed 1 files; Failed processing 0 files\n";
        let after = "acltest BUILTIN\\Administrators:(OI)(CI)(F)\n        NT AUTHORITY\\SYSTEM:(OI)(CI)(F)\n        PC\\dev:(OI)(CI)(F)\n\nSuccessfully processed 1 files; Failed processing 0 files\n";
        assert!(has_inherited_entries(before));
        assert!(!has_inherited_entries(after));
    }

    fn system() -> Vec<PathBuf> {
        vec![PathBuf::from(r"C:\Windows"), PathBuf::from(r"C:\Program Files")]
    }

    #[test]
    fn shared_folders_are_refused() {
        let profile = Path::new(r"C:\Users\dev");
        for shared in [r"C:\", r"D:\", r"C:\Users", r"C:\Windows\Temp", r"C:\Program Files\Kaarrot"] {
            let err = ensure_private(Path::new(shared), profile, "S-1-5-21-1-2-3-1001", &system())
                .unwrap_err();
            assert!(err.contains("left alone"), "{shared}: {err}");
        }
    }

    #[test]
    fn a_folder_inside_the_profile_is_left_alone() {
        let outcome = ensure_private(
            Path::new(r"C:\Users\dev\AppData\Local\com.kaarrot.app"),
            Path::new(r"C:\Users\dev"),
            "S-1-5-21-1-2-3-1001",
            &system(),
        )
        .unwrap();
        assert_eq!(outcome, DataFolderPrivacy::InsideProfile);
    }

    fn own_sid() -> String {
        let out = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        text.trim().rsplit(',').next().unwrap().trim_matches('"').to_owned()
    }

    #[test]
    fn a_folder_outside_the_profile_is_made_private_and_stays_usable() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(data.join("binaries")).unwrap();
        std::fs::write(data.join("binaries").join("tool.exe"), b"x").unwrap();
        let not_the_parent = tmp.path().join("elsewhere");
        let sid = own_sid();

        assert!(matches!(
            ensure_private(&data, &not_the_parent, &sid, &system()).unwrap(),
            DataFolderPrivacy::MadePrivate | DataFolderPrivacy::AlreadyPrivate
        ));
        std::fs::write(data.join("binaries").join("after.txt"), b"still writable").unwrap();
        assert_eq!(
            ensure_private(&data, &not_the_parent, &sid, &system()).unwrap(),
            DataFolderPrivacy::AlreadyPrivate
        );
    }
}
