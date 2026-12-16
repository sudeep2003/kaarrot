use std::io::ErrorKind;

pub type BindOutcome = Result<(), ErrorKind>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesiredPairAction {
    KeepDesired,
    UseFallback,
    HardFail(ErrorKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackPairAction {
    KeepFallback,
    BothFailed,
}

#[must_use]
pub fn classify_desired(http: BindOutcome, https: BindOutcome) -> DesiredPairAction {
    if http.is_ok() && https.is_ok() {
        return DesiredPairAction::KeepDesired;
    }
    if let Err(k) = http {
        if !is_retry_kind(k) {
            return DesiredPairAction::HardFail(k);
        }
    }
    if let Err(k) = https {
        if !is_retry_kind(k) {
            return DesiredPairAction::HardFail(k);
        }
    }
    DesiredPairAction::UseFallback
}

#[must_use]
pub fn classify_fallback(http: BindOutcome, https: BindOutcome) -> FallbackPairAction {
    if http.is_ok() && https.is_ok() {
        FallbackPairAction::KeepFallback
    } else {
        FallbackPairAction::BothFailed
    }
}

#[must_use]
pub fn is_retry_kind(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::PermissionDenied | ErrorKind::AddrInUse | ErrorKind::AddrNotAvailable
    )
}

pub const PRIVILEGED_PORT_CEILING: u16 = 1024;

#[must_use]
pub fn strip_privileged_desired(desired: (u16, u16), fallback: (u16, u16)) -> (u16, u16) {
    if is_privileged(desired.0) || is_privileged(desired.1) {
        fallback
    } else {
        desired
    }
}

fn is_privileged(port: u16) -> bool {
    port != 0 && port < PRIVILEGED_PORT_CEILING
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
    fn both_ok_keeps_desired() {
        assert_eq!(
            classify_desired(Ok(()), Ok(())),
            DesiredPairAction::KeepDesired
        );
    }

    #[test]
    fn http_permission_denied_falls_back() {
        assert_eq!(
            classify_desired(Err(ErrorKind::PermissionDenied), Ok(())),
            DesiredPairAction::UseFallback
        );
    }

    #[test]
    fn https_addr_in_use_falls_back() {
        assert_eq!(
            classify_desired(Ok(()), Err(ErrorKind::AddrInUse)),
            DesiredPairAction::UseFallback
        );
    }

    #[test]
    fn addr_not_available_falls_back() {
        assert_eq!(
            classify_desired(Err(ErrorKind::AddrNotAvailable), Ok(())),
            DesiredPairAction::UseFallback
        );
    }

    #[test]
    fn both_retry_kinds_falls_back() {
        assert_eq!(
            classify_desired(Err(ErrorKind::PermissionDenied), Err(ErrorKind::AddrInUse)),
            DesiredPairAction::UseFallback
        );
    }

    #[test]
    fn hard_kind_on_http_short_circuits() {
        let action = classify_desired(Err(ErrorKind::InvalidInput), Err(ErrorKind::AddrInUse));
        assert_eq!(action, DesiredPairAction::HardFail(ErrorKind::InvalidInput));
    }

    #[test]
    fn hard_kind_on_https_when_http_ok() {
        let action = classify_desired(Ok(()), Err(ErrorKind::InvalidInput));
        assert_eq!(action, DesiredPairAction::HardFail(ErrorKind::InvalidInput));
    }

    #[test]
    fn http_hard_takes_precedence_over_https_hard() {
        let action = classify_desired(Err(ErrorKind::InvalidInput), Err(ErrorKind::Unsupported));
        assert_eq!(action, DesiredPairAction::HardFail(ErrorKind::InvalidInput));
    }

    #[test]
    fn retry_kind_on_http_lets_hard_kind_on_https_decide() {
        let action = classify_desired(
            Err(ErrorKind::PermissionDenied),
            Err(ErrorKind::InvalidInput),
        );
        assert_eq!(action, DesiredPairAction::HardFail(ErrorKind::InvalidInput));
    }

    #[test]
    fn fallback_both_ok_keeps() {
        assert_eq!(
            classify_fallback(Ok(()), Ok(())),
            FallbackPairAction::KeepFallback
        );
    }

    #[test]
    fn fallback_any_failure_is_both_failed() {
        assert_eq!(
            classify_fallback(Err(ErrorKind::AddrInUse), Ok(())),
            FallbackPairAction::BothFailed
        );
        assert_eq!(
            classify_fallback(Ok(()), Err(ErrorKind::PermissionDenied)),
            FallbackPairAction::BothFailed
        );
        assert_eq!(
            classify_fallback(Err(ErrorKind::AddrInUse), Err(ErrorKind::PermissionDenied)),
            FallbackPairAction::BothFailed
        );
    }

    #[test]
    fn retry_kind_classification() {
        assert!(is_retry_kind(ErrorKind::PermissionDenied));
        assert!(is_retry_kind(ErrorKind::AddrInUse));
        assert!(is_retry_kind(ErrorKind::AddrNotAvailable));
        assert!(!is_retry_kind(ErrorKind::InvalidInput));
        assert!(!is_retry_kind(ErrorKind::Unsupported));
        assert!(!is_retry_kind(ErrorKind::NotFound));
        assert!(!is_retry_kind(ErrorKind::Other));
    }

    #[test]
    fn default_privileged_pair_collapses_to_fallback() {
        assert_eq!(
            strip_privileged_desired((80, 443), (8080, 8443)),
            (8080, 8443)
        );
    }

    #[test]
    fn rootless_desired_passes_through() {
        assert_eq!(
            strip_privileged_desired((8080, 8443), (9080, 9443)),
            (8080, 8443)
        );
    }

    #[test]
    fn either_privileged_side_collapses_whole_pair() {
        assert_eq!(
            strip_privileged_desired((80, 8443), (8080, 8443)),
            (8080, 8443)
        );
        assert_eq!(
            strip_privileged_desired((8080, 443), (8080, 8443)),
            (8080, 8443)
        );
    }

    #[test]
    fn ephemeral_zero_is_not_privileged() {
        assert_eq!(strip_privileged_desired((0, 0), (8080, 8443)), (0, 0));
    }

    #[test]
    fn privileged_ceiling_is_exclusive() {
        assert_eq!(
            strip_privileged_desired((1023, 1023), (8080, 8443)),
            (8080, 8443)
        );
        assert_eq!(
            strip_privileged_desired((1024, 1024), (8080, 8443)),
            (1024, 1024)
        );
    }
}
