use std::fmt;

use thiserror::Error;

const MAX_PATH_LEN: usize = 4096;

const MAX_NAME_LEN: usize = 64;

pub fn validate_ext_name(name: &str) -> Result<(), ExtError> {
    let err = |reason| Err(ExtError::Name { reason });
    if name.is_empty() {
        return err(NameErrorReason::Empty);
    }
    if name.len() > MAX_NAME_LEN {
        return err(NameErrorReason::TooLong);
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return err(NameErrorReason::IllegalCharacter);
    }
    Ok(())
}

fn file_component(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        Some(i) => path.get(i + 1..).unwrap_or(""),
        None => path,
    }
}

fn is_module_file(path: &str) -> bool {
    let name = file_component(path);
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    if dot == 0 {
        return false;
    }
    let Some(ext) = name.get(dot + 1..) else {
        return false;
    };
    ext == "so" || ext.eq_ignore_ascii_case("dll")
}

fn is_absolute_any(path: &str) -> bool {
    let b = path.as_bytes();
    if matches!((b.first(), b.get(1)), (Some(b'\\'), Some(b'\\'))) {
        return true;
    }
    if b.first() == Some(&b'/') {
        return true;
    }
    matches!(
        (b.first(), b.get(1), b.get(2)),
        (Some(c), Some(b':'), Some(b'\\' | b'/')) if c.is_ascii_alphabetic()
    )
}

pub fn validate_ext_path(path: &str) -> Result<(), ExtError> {
    let err = |reason| Err(ExtError::Path { reason });
    if path.is_empty() {
        return err(PathErrorReason::Empty);
    }
    if path.len() > MAX_PATH_LEN {
        return err(PathErrorReason::TooLong);
    }
    if !is_absolute_any(path) {
        return err(PathErrorReason::NotAbsolute);
    }
    if !is_module_file(path) {
        return err(PathErrorReason::NotSharedObject);
    }
    if path
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\0' | '$'))
    {
        return err(PathErrorReason::IllegalCharacter);
    }
    Ok(())
}

pub fn validate_entry(name: &str, path: &str, zend: bool) -> Result<(), ExtError> {
    let _ = zend;
    validate_ext_path(path)?;
    validate_ext_name(name)?;
    Ok(())
}

#[must_use]
pub fn default_name_from_path(path: &str) -> Option<String> {
    let name = file_component(path);
    let stem = strip_module_suffix(name);
    if stem.is_empty() {
        return None;
    }
    Some(stem.to_owned())
}

fn strip_module_suffix(name: &str) -> &str {
    if let Some(stem) = name.strip_suffix(".so") {
        return stem;
    }
    match name.len().checked_sub(4) {
        Some(cut) if name.get(cut..).is_some_and(|s| s.eq_ignore_ascii_case(".dll")) => {
            name.get(..cut).unwrap_or(name)
        }
        _ => name,
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExtError {
    #[error("invalid extension name: {reason}")]
    Name {
        reason: NameErrorReason,
    },
    #[error("invalid extension path: {reason}")]
    Path {
        reason: PathErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NameErrorReason {
    Empty,
    TooLong,
    IllegalCharacter,
}

impl fmt::Display for NameErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "name must not be empty",
            Self::TooLong => "name is too long",
            Self::IllegalCharacter => "name may only contain letters, digits, '_' and '-'",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathErrorReason {
    Empty,
    TooLong,
    NotAbsolute,
    NotSharedObject,
    IllegalCharacter,
}

impl fmt::Display for PathErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "path must not be empty",
            Self::TooLong => "path is too long",
            Self::NotAbsolute => "path must be absolute",
            Self::NotSharedObject => "path must end in .so or .dll",
            Self::IllegalCharacter => "path contains an illegal character",
        };
        f.write_str(msg)
    }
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

    const PATH_CASES: &[(&str, Option<PathErrorReason>)] = &[
        (r"C:\php\ext\php_xdebug.dll", None),
        (r"c:\php\ext\php_gd.dll", None),
        (r"C:/php/ext/php_gd.dll", None),
        (r"C:\Program Files\PHP\ext\php_curl.dll", None),
        (r"C:\php\ext\PHP_GD.DLL", None),
        (r"Z:\php\ext\php_redis.dll", None),
        (r"\\build\share\php\ext\php_gd.dll", None),
        (r"\\build\share\ext\php_gd.dll", None),
        (r"//build/share/ext/php_gd.dll", None),
        ("/opt/homebrew/lib/php/pecl/20250925/scrypt.so", None),
        ("/usr/lib/php/20230831/xdebug.so", None),
        ("/space dir/x.so", None),
        ("relative/x.so", Some(PathErrorReason::NotAbsolute)),
        (r"ext\php_gd.dll", Some(PathErrorReason::NotAbsolute)),
        (r"\php\ext\php_gd.dll", Some(PathErrorReason::NotAbsolute)),
        (r"C:php_gd.dll", Some(PathErrorReason::NotAbsolute)),
        ("C:", Some(PathErrorReason::NotAbsolute)),
        ("1:\\x.dll", Some(PathErrorReason::NotAbsolute)),
        ("/a/x.dylib", Some(PathErrorReason::NotSharedObject)),
        (r"C:\php\ext\php_gd.exe", Some(PathErrorReason::NotSharedObject)),
        (r"C:\php\ext\php_gd", Some(PathErrorReason::NotSharedObject)),
        (r"C:\php\ext\", Some(PathErrorReason::NotSharedObject)),
        ("/a/b/", Some(PathErrorReason::NotSharedObject)),
        ("/a/.so", Some(PathErrorReason::NotSharedObject)),
        (r"C:\a\.dll", Some(PathErrorReason::NotSharedObject)),
        ("/a/x.SO", Some(PathErrorReason::NotSharedObject)),
        (r"C:\php.dll\ext\php_gd.exe", Some(PathErrorReason::NotSharedObject)),
        (r#"/a/"evil".so"#, Some(PathErrorReason::IllegalCharacter)),
        (r#"C:\a\"evil".dll"#, Some(PathErrorReason::IllegalCharacter)),
        ("/a/new\nline.so", Some(PathErrorReason::IllegalCharacter)),
        ("C:\\a\\new\nline.dll", Some(PathErrorReason::IllegalCharacter)),
        ("/a/${HOME}/x.so", Some(PathErrorReason::IllegalCharacter)),
        (r"C:\a\${HOME}\x.dll", Some(PathErrorReason::IllegalCharacter)),
        (r"C:\a\x$.dll", Some(PathErrorReason::IllegalCharacter)),
        ("/a/\0x.so", Some(PathErrorReason::IllegalCharacter)),
        ("C:\\a\\tab\there.dll", Some(PathErrorReason::IllegalCharacter)),
        ("", Some(PathErrorReason::Empty)),
    ];

    #[test]
    fn path_table_holds_on_every_platform() {
        for (path, expected) in PATH_CASES {
            let got = validate_ext_path(path);
            match (expected, &got) {
                (None, Ok(())) => {}
                (Some(want), Err(ExtError::Path { reason })) if reason == want => {}
                _ => panic!("validate_ext_path({path:?}) = {got:?}, expected {expected:?}"),
            }
        }
    }

    #[test]
    fn valid_name_and_path_pass() {
        validate_ext_name("scrypt").unwrap();
        validate_ext_name("my_ext-2").unwrap();
        validate_ext_path("/opt/homebrew/lib/php/pecl/20250925/scrypt.so").unwrap();
        validate_ext_path("/space dir/x.so").unwrap();
        validate_entry("scrypt", "/a/scrypt.so", false).unwrap();
        validate_entry("xdebug", "/a/xdebug.so", true).unwrap();
    }

    #[test]
    fn a_windows_entry_validates_end_to_end() {
        validate_entry("php_xdebug", r"C:\php\ext\php_xdebug.dll", true).unwrap();
        validate_entry("php_gd", r"C:\Program Files\PHP\ext\php_gd.dll", false).unwrap();
        validate_entry("php_redis", r"\\build\share\ext\php_redis.dll", false).unwrap();
    }

    #[test]
    fn a_derived_windows_name_is_usable_as_a_name() {
        let derived = default_name_from_path(r"C:\php\ext\php_xdebug.dll").unwrap();
        assert_eq!(derived, "php_xdebug");
        validate_ext_name(&derived).unwrap();

        let unc = default_name_from_path(r"\\build\share\ext\php_gd.DLL").unwrap();
        assert_eq!(unc, "php_gd");
        validate_ext_name(&unc).unwrap();
    }

    #[test]
    fn an_over_long_path_is_rejected_before_anything_else() {
        let long = format!("C:\\{}\\x.dll", "a".repeat(MAX_PATH_LEN));
        assert!(matches!(
            validate_ext_path(&long),
            Err(ExtError::Path {
                reason: PathErrorReason::TooLong
            })
        ));
    }

    #[test]
    fn name_rejections() {
        assert!(matches!(
            validate_ext_name(""),
            Err(ExtError::Name {
                reason: NameErrorReason::Empty
            })
        ));
        assert!(matches!(
            validate_ext_name("bad name"),
            Err(ExtError::Name {
                reason: NameErrorReason::IllegalCharacter
            })
        ));
        assert!(matches!(
            validate_ext_name("dots.not.allowed"),
            Err(ExtError::Name {
                reason: NameErrorReason::IllegalCharacter
            })
        ));
        assert!(matches!(
            validate_ext_name(&"x".repeat(MAX_NAME_LEN + 1)),
            Err(ExtError::Name {
                reason: NameErrorReason::TooLong
            })
        ));
    }

    #[test]
    fn path_rejections() {
        assert!(matches!(
            validate_ext_path("relative/x.so"),
            Err(ExtError::Path {
                reason: PathErrorReason::NotAbsolute
            })
        ));
        assert!(matches!(
            validate_ext_path("/a/x.dylib"),
            Err(ExtError::Path {
                reason: PathErrorReason::NotSharedObject
            })
        ));
        assert!(matches!(
            validate_ext_path("/a/\"evil\".so"),
            Err(ExtError::Path {
                reason: PathErrorReason::IllegalCharacter
            })
        ));
        assert!(matches!(
            validate_ext_path("/a/new\nline.so"),
            Err(ExtError::Path {
                reason: PathErrorReason::IllegalCharacter
            })
        ));
        assert!(matches!(
            validate_ext_path("/a/${HOME}/x.so"),
            Err(ExtError::Path {
                reason: PathErrorReason::IllegalCharacter
            })
        ));
        assert!(matches!(
            validate_ext_path(""),
            Err(ExtError::Path {
                reason: PathErrorReason::Empty
            })
        ));
    }

    #[test]
    fn default_name_derivation() {
        assert_eq!(
            default_name_from_path("/a/b/scrypt.so").as_deref(),
            Some("scrypt")
        );
        assert_eq!(default_name_from_path("/a/b/x.so").as_deref(), Some("x"));
        assert_eq!(default_name_from_path("/").as_deref(), None);
    }

    #[test]
    fn error_display_non_empty() {
        for r in [
            NameErrorReason::Empty,
            NameErrorReason::TooLong,
            NameErrorReason::IllegalCharacter,
        ] {
            assert!(!r.to_string().is_empty());
        }
        for r in [
            PathErrorReason::Empty,
            PathErrorReason::TooLong,
            PathErrorReason::NotAbsolute,
            PathErrorReason::NotSharedObject,
            PathErrorReason::IllegalCharacter,
        ] {
            assert!(!r.to_string().is_empty());
        }
    }
}
