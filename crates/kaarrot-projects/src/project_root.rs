use std::path::{Component, Path, PathBuf, Prefix};

pub(crate) fn check_project_root(
    root: &Path,
    data_dir: &Path,
    system_dirs: &[PathBuf],
) -> Result<(), String> {
    if !is_plain_absolute(root) {
        return Err(format!(
            "`{}` is not a full folder path — use one like D:\\Sites\\shop.",
            root.display()
        ));
    }
    let root_key = path_key(root);

    let data_key = path_key(data_dir);
    if overlaps(&root_key, &data_key) {
        return Err(format!(
            "`{}` is, or contains, Kaarrot's own data folder ({}). The web server would serve \
             its certificate keys and database — choose a folder outside it.",
            root.display(),
            data_dir.display()
        ));
    }

    if let Some(system) = system_dirs
        .iter()
        .find(|dir| overlaps(&root_key, &path_key(dir)))
    {
        return Err(format!(
            "`{}` is, or contains, a system folder ({}) — choose a folder of your own, like \
             D:\\Sites\\shop.",
            root.display(),
            system.display()
        ));
    }
    Ok(())
}

pub(crate) fn system_dirs() -> Vec<PathBuf> {
    kaarrot_platform::data_privacy::system_dirs()
}

fn is_plain_absolute(path: &Path) -> bool {
    let odd_prefix = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(
            prefix.kind(),
            Prefix::Verbatim(_) | Prefix::VerbatimUNC(..) | Prefix::VerbatimDisk(_) | Prefix::DeviceNS(_)
        )
    );
    path.is_absolute() && !odd_prefix
}

fn path_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace('/', "\\");
    let text = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text
    };
    text.trim_end_matches('\\').to_lowercase()
}

fn overlaps(a: &str, b: &str) -> bool {
    within(a, b) || within(b, a)
}

fn within(child: &str, parent: &str) -> bool {
    child == parent
        || child
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const DATA: &str = r"C:\Users\dev\AppData\Local\com.kaarrot.app";

    fn check(root: &str) -> Result<(), String> {
        check_project_root(
            Path::new(root),
            Path::new(DATA),
            &[PathBuf::from(r"C:\Windows"), PathBuf::from(r"C:\Program Files")],
        )
    }

    #[test]
    fn ordinary_project_folders_are_accepted() {
        for ok in [
            r"D:\Sites\shop",
            r"C:\Users\dev\Kaarrot\shop",
            r"C:\Users\dev\AppData\Local\com.kaarrot.app-other\shop",
            r"\\nas\web\shop",
        ] {
            assert!(check(ok).is_ok(), "{ok}: {:?}", check(ok));
        }
    }

    #[test]
    fn a_relative_or_device_path_is_refused() {
        for bad in [r"shop", r"Sites\shop", r"\Sites\shop", r"C:shop", r"\\?\C:\Sites\shop", r"\\.\C:\x"] {
            let err = check(bad).unwrap_err();
            assert!(err.contains("not a full folder path"), "{bad}: {err}");
        }
    }

    #[test]
    fn the_data_folder_is_never_a_project() {
        for bad in [
            DATA,
            r"C:\Users\dev\AppData\Local\com.kaarrot.app\certs",
            r"c:/users/DEV/appdata/local/COM.KAARROT.APP/sites/x",
            r"C:\Users\dev\Kaarrot\..\AppData\Local\com.kaarrot.app\x",
            r"C:\Users\dev",
            r"C:\Users\dev\",
            r"C:\Users",
            r"C:\",
        ] {
            let err = check(bad).unwrap_err();
            assert!(err.contains("data folder"), "{bad}: {err}");
        }
    }

    #[test]
    fn system_folders_are_refused() {
        for bad in [r"C:\Windows\Temp\shop", r"C:\Program Files\shop", r"C:\WINDOWS"] {
            let err = check(bad).unwrap_err();
            assert!(err.contains("system folder"), "{bad}: {err}");
        }
    }
}
