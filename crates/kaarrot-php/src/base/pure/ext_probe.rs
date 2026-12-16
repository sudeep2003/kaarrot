use thiserror::Error;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExtLoadError {
    #[error("PHP could not load the extension (check the path, architecture, and dependencies)")]
    NotLoadable,
    #[error("the extension was built for a different PHP version")]
    AbiMismatch,
    #[error("this is a regular extension, not a Zend extension - retry without --zend")]
    NotZend,
    #[error("this is a Zend extension - retry with --zend")]
    IsZend,
    #[error("the extension failed to load")]
    Unknown,
    #[error("could not run the extension load-probe")]
    SpawnFailed,
}

pub fn interpret_probe(exit_ok: bool, diagnostics: &str) -> Result<(), ExtLoadError> {
    let s = diagnostics.to_ascii_lowercase();
    if s.contains("valid zend extension") {
        return Err(ExtLoadError::NotZend);
    }
    if s.contains("as it is a zend extension")
        || s.contains("is a zend extension and")
        || s.contains("must be loaded as a zend extension")
    {
        return Err(ExtLoadError::IsZend);
    }
    if s.contains("module api")
        || s.contains("which is not compatible")
        || s.contains("compiled with a different")
    {
        return Err(ExtLoadError::AbiMismatch);
    }
    if s.contains("unable to load dynamic library") || s.contains("failed loading") {
        return Err(ExtLoadError::NotLoadable);
    }
    if !exit_ok {
        return Err(ExtLoadError::Unknown);
    }
    Ok(())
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
    fn clean_load_is_ok() {
        interpret_probe(true, "").unwrap();
        interpret_probe(true, "[PHP Modules]\nscrypt\nstandard\n").unwrap();
    }

    #[test]
    fn unrelated_warning_is_still_ok() {
        interpret_probe(
            true,
            "PHP Warning: Module 'scrypt' already loaded in Unknown",
        )
        .unwrap();
        interpret_probe(true, "PHP Deprecated: something in Unknown on line 0").unwrap();
    }

    #[test]
    fn unable_to_load_is_not_loadable_even_on_exit_zero() {
        let stderr = "PHP Warning:  PHP Startup: Unable to load dynamic library \
             'scrypt.so' (tried: /a/scrypt.so (dlopen failed)) in Unknown on line 0";
        assert_eq!(
            interpret_probe(true, stderr),
            Err(ExtLoadError::NotLoadable)
        );
    }

    #[test]
    fn zend_flag_mismatches() {
        assert_eq!(
            interpret_probe(
                true,
                "Failed loading /a/scrypt.so:  ... doesn't appear to be a valid Zend extension"
            ),
            Err(ExtLoadError::NotZend)
        );
        assert_eq!(
            interpret_probe(true, "Cannot load xdebug - it as it is a Zend extension"),
            Err(ExtLoadError::IsZend)
        );
    }

    #[test]
    fn zend_extension_custom_guard_is_iszend() {
        assert_eq!(
            interpret_probe(
                true,
                "PHP Warning: Xdebug MUST be loaded as a Zend extension in Unknown on line 0"
            ),
            Err(ExtLoadError::IsZend)
        );
    }

    #[test]
    fn abi_mismatch_detected() {
        let stderr = "PHP Warning:  PHP Startup: scrypt: Unable to initialize module\n\
             Module compiled with module API=20210902\nPHP    compiled with module API=20230831";
        assert_eq!(
            interpret_probe(true, stderr),
            Err(ExtLoadError::AbiMismatch)
        );
    }

    #[test]
    fn nonzero_exit_without_marker_is_unknown() {
        assert_eq!(
            interpret_probe(false, "segfault"),
            Err(ExtLoadError::Unknown)
        );
    }
}
