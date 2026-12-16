pub const SEPARATOR: char = ';';

pub const SEPARATOR_STR: &str = ";";

#[must_use]
pub fn key(entry: &str) -> String {
    let trimmed = entry.trim().trim_matches('"').trim();
    let folded: String = trimmed
        .chars()
        .map(|c| if c == '/' { '\\' } else { c })
        .collect();
    let stripped = folded.trim_end_matches('\\');
    let stripped = if stripped.ends_with(':') {
        folded.as_str()
    } else {
        stripped
    };
    stripped.to_lowercase()
}

#[must_use]
pub fn contains(value: &str, entry: &str) -> bool {
    let wanted = key(entry);
    !wanted.is_empty() && value.split(SEPARATOR).any(|part| key(part) == wanted)
}

#[must_use]
pub fn prepend(value: &str, entry: &str) -> Option<String> {
    if entry.trim().is_empty() || contains(value, entry) {
        return None;
    }
    if value.is_empty() {
        return Some(entry.to_owned());
    }
    Some(format!("{entry}{SEPARATOR}{value}"))
}

#[must_use]
pub fn remove(value: &str, entry: &str) -> Option<String> {
    if !contains(value, entry) {
        return None;
    }
    let wanted = key(entry);
    let kept: Vec<&str> = value
        .split(SEPARATOR)
        .filter(|part| key(part) != wanted)
        .collect();
    Some(kept.join(SEPARATOR_STR))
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

    const SHIM: &str = r"C:\Users\a\AppData\Roaming\com.kaarrot.app\bin";

    #[test]
    fn key_folds_case_slashes_and_a_trailing_separator() {
        assert_eq!(key(r"C:\Tools\Bin"), key(r"c:/tools/bin\"));
        assert_eq!(key(r"  C:\Tools\Bin  "), key(r"C:\Tools\Bin"));
        assert_eq!(key(r#""C:\Tools\Bin""#), key(r"C:\Tools\Bin"));
    }

    #[test]
    fn key_keeps_a_drive_root_separator() {
        assert_eq!(key(r"C:\"), r"c:\");
        assert_ne!(key(r"C:\"), key("C:"));
    }

    #[test]
    fn contains_matches_alternative_spellings() {
        let value = format!(r"C:\one;{SHIM}\;C:\two");
        assert!(contains(&value, SHIM));
        assert!(contains(&value, &SHIM.to_uppercase()));
        assert!(contains(&value, &SHIM.replace('\\', "/")));
        assert!(!contains(&value, r"C:\three"));
    }

    #[test]
    fn prepend_is_idempotent() {
        let first = prepend(r"C:\one;C:\two", SHIM).unwrap();
        assert!(first.starts_with(SHIM), "{first}");
        assert_eq!(prepend(&first, SHIM), None);
    }

    #[test]
    fn prepend_wins_over_an_existing_interpreter() {
        let value = prepend(r"D:\other\php;C:\windows", SHIM).unwrap();
        let first = value.split(SEPARATOR).next().unwrap();
        assert_eq!(key(first), key(SHIM));
    }

    #[test]
    fn prepend_into_an_empty_value_adds_no_separator() {
        assert_eq!(prepend("", SHIM), Some(SHIM.to_owned()));
    }

    #[test]
    fn prepend_refuses_an_empty_entry() {
        assert_eq!(prepend(r"C:\one", "   "), None);
    }

    #[test]
    fn remove_is_the_exact_inverse_of_prepend() {
        for original in [
            r"C:\one;C:\two",
            r"C:\one;C:\two;",
            r"%USERPROFILE%\bin;C:\one;",
            "",
            ";",
        ] {
            let installed = prepend(original, SHIM).unwrap();
            assert_eq!(
                remove(&installed, SHIM).as_deref(),
                Some(original),
                "round trip failed for {original:?}"
            );
        }
    }

    #[test]
    fn remove_reports_nothing_to_do() {
        assert_eq!(remove(r"C:\one;C:\two", SHIM), None);
        assert_eq!(remove("", SHIM), None);
    }

    #[test]
    fn remove_takes_only_our_entry() {
        let value = format!(r"%PNPM_HOME%\bin;{SHIM};D:\php;");
        assert_eq!(
            remove(&value, SHIM).unwrap(),
            r"%PNPM_HOME%\bin;D:\php;"
        );
    }

    #[test]
    fn remove_clears_every_spelling_of_our_entry() {
        let value = format!(r"{SHIM};C:\one;{}\;C:\two", SHIM.to_uppercase());
        assert_eq!(remove(&value, SHIM).unwrap(), r"C:\one;C:\two");
    }

    #[test]
    fn variable_references_are_never_expanded() {
        let value = r"%APPDATA%\com.kaarrot.app\bin";
        assert!(!contains(value, SHIM));
        assert_eq!(remove(value, SHIM), None);
    }
}
