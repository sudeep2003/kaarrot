pub const MINIMUM: (u32, u32) = (14, 30);

#[cfg(windows)]
#[must_use]
pub fn installed_x64() -> Option<(u32, u32, u32)> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    const KEY: &str = r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64";
    [KEY_WOW64_64KEY, KEY_WOW64_32KEY]
        .into_iter()
        .filter_map(|view| {
            let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
                .open_subkey_with_flags(KEY, KEY_READ | view)
                .ok()?;
            let installed: u32 = key.get_value("Installed").ok()?;
            if installed != 1 {
                return None;
            }
            let major: u32 = key.get_value("Major").ok()?;
            let minor: u32 = key.get_value("Minor").ok()?;
            let build: u32 = key.get_value("Bld").unwrap_or(0);
            Some((major, minor, build))
        })
        .max()
}

#[cfg(not(windows))]
#[must_use]
pub fn installed_x64() -> Option<(u32, u32, u32)> {
    None
}

#[must_use]
pub fn is_sufficient(installed: Option<(u32, u32, u32)>) -> bool {
    installed.is_some_and(|(major, minor, _)| (major, minor) >= MINIMUM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_visual_studio_2022_runtime_or_newer_is_enough() {
        assert!(!is_sufficient(None), "missing");
        assert!(!is_sufficient(Some((14, 0, 24215))), "the 2015 runtime");
        assert!(!is_sufficient(Some((14, 29, 30133))), "the 2019 runtime");
        assert!(is_sufficient(Some((14, 30, 30704))));
        assert!(is_sufficient(Some((14, 51, 36247))));
        assert!(is_sufficient(Some((15, 0, 0))));
    }

    #[cfg(windows)]
    #[test]
    fn the_registry_reads_as_a_version_or_nothing() {
        if let Some((major, minor, _)) = installed_x64() {
            assert!(major >= 14 && minor < 1000, "{major}.{minor}");
        }
    }
}
