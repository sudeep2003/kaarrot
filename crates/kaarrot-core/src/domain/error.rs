use std::fmt;

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DomainError {
    #[error("invalid PHP version {input:?}: {reason}")]
    InvalidPhpVersion {
        input: String,
        reason: PhpVersionErrorReason,
    },

    #[error("invalid TLD {input:?}: {reason}")]
    InvalidTld {
        input: String,
        reason: TldErrorReason,
    },

    #[error("site {name:?} already exists in router")]
    DuplicateSite {
        name: String,
    },

    #[error("site {name:?} not found in router")]
    SiteNotFound {
        name: String,
    },

    #[error("invalid site name {name:?}: {reason}")]
    InvalidSiteName {
        name: String,
        reason: SiteNameErrorReason,
    },

    #[error("invalid domain {input:?}: {reason}")]
    InvalidDomain {
        input: String,
        reason: DomainErrorReason,
    },

    #[error("domain {domain:?} already routes to another site")]
    DuplicateDomain {
        domain: String,
    },

    #[error("invalid proxy target {input:?}: {reason}")]
    InvalidUpstreamTarget {
        input: String,
        reason: UpstreamTargetErrorReason,
    },

    #[error("proxy name {name:?} is invalid: {reason}")]
    InvalidProxyName {
        name: String,
        reason: ProxyNameErrorReason,
    },

    #[error("invalid proxy rule prefix {input:?}: {reason}")]
    InvalidProxyRule {
        input: String,
        reason: ProxyRuleErrorReason,
    },

    #[error("invalid route rule {input:?}: {reason}")]
    InvalidRouteRule {
        input: String,
        reason: RouteRuleErrorReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UpstreamTargetErrorReason {
    Empty,
    MissingScheme,
    UnsupportedScheme,
    HasCredentials,
    HasPathOrQuery,
    MissingHost,
    InvalidHost,
    InvalidPort,
}

impl fmt::Display for UpstreamTargetErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "target must not be empty",
            Self::MissingScheme => "target must start with http:// or https://",
            Self::UnsupportedScheme => "target scheme must be http or https",
            Self::HasCredentials => "target must not contain credentials",
            Self::HasPathOrQuery => "target must not contain a path, query, or fragment",
            Self::MissingHost => "target host must not be empty",
            Self::InvalidHost => "target host is not a valid IP or hostname",
            Self::InvalidPort => "target port must be a number in 1..=65535",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProxyNameErrorReason {
    Wildcard,
    Shape(DomainErrorReason),
}

impl fmt::Display for ProxyNameErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wildcard => f.write_str("a proxy name must not be a wildcard"),
            Self::Shape(reason) => reason.fmt(f),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProxyRuleErrorReason {
    Empty,
    NotAbsolute,
    ContainsDotDot,
    ContainsControl,
}

impl fmt::Display for ProxyRuleErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "prefix must not be empty",
            Self::NotAbsolute => "prefix must begin with '/'",
            Self::ContainsDotDot => "prefix must not contain a '..' component",
            Self::ContainsControl => "prefix must not contain control characters",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RouteRuleErrorReason {
    EmptyPrefix,
    PrefixNotAbsolute,
    PrefixContainsControl,
    PrefixContainsDotDot,
    EmptyTarget,
    InvalidTarget,
}

impl fmt::Display for RouteRuleErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::EmptyPrefix => "prefix must not be empty",
            Self::PrefixNotAbsolute => "prefix must begin with '/'",
            Self::PrefixContainsControl => "prefix must not contain control characters",
            Self::PrefixContainsDotDot => "prefix must not contain a '..' component",
            Self::EmptyTarget => "target must not be empty",
            Self::InvalidTarget => "target must be a relative path with no '..' component",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SiteNameErrorReason {
    Empty,
    ContainsDot,
    InvalidCharacter,
    LabelTooLong,
    LeadingOrTrailingHyphen,
}

impl fmt::Display for SiteNameErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "site name must not be empty",
            Self::ContainsDot => "site name must not contain '.'",
            Self::InvalidCharacter => "site name may only contain [a-z0-9-]",
            Self::LabelTooLong => "site name exceeds 63 bytes",
            Self::LeadingOrTrailingHyphen => "site name must not start or end with '-'",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DomainErrorReason {
    Empty,
    EmptyLabel,
    NotUnderTld,
    MisplacedWildcard,
    BareWildcard,
    InvalidCharacter,
    LabelTooLong,
    LeadingOrTrailingHyphen,
    TooLong,
}

impl fmt::Display for DomainErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "domain must not be empty",
            Self::EmptyLabel => "domain must not contain an empty label",
            Self::NotUnderTld => "domain must be a subdomain of the configured TLD",
            Self::MisplacedWildcard => "'*' is only allowed as the leftmost label",
            Self::BareWildcard => "a bare '*' wildcard is not allowed",
            Self::InvalidCharacter => "domain labels may only contain [a-z0-9-]",
            Self::LabelTooLong => "domain label exceeds 63 bytes",
            Self::LeadingOrTrailingHyphen => "domain labels must not start or end with '-'",
            Self::TooLong => "domain exceeds 253 bytes",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PhpVersionErrorReason {
    Empty,
    MissingMinor,
    NonNumeric,
    UnsupportedPrefix,
    MajorOutOfRange,
    MinorOutOfRange,
}

impl fmt::Display for PhpVersionErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "input is empty",
            Self::MissingMinor => "missing minor version",
            Self::NonNumeric => "version parts must be ASCII digits",
            Self::UnsupportedPrefix => "only the ASCII \"php\" prefix is accepted",
            Self::MajorOutOfRange => "major version must be 5..=9",
            Self::MinorOutOfRange => "minor version must be 0..=99",
        };
        f.write_str(msg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TldErrorReason {
    Empty,
    LeadingOrTrailingDot,
    ConsecutiveDots,
    ContainsWhitespace,
    NonAscii,
    InvalidCharacter,
    LabelTooLong,
    LeadingOrTrailingHyphen,
    TooLong,
}

impl fmt::Display for TldErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "tld must not be empty",
            Self::LeadingOrTrailingDot => "tld must not have a leading or trailing dot",
            Self::ConsecutiveDots => "tld must not contain consecutive dots",
            Self::ContainsWhitespace => "tld must not contain whitespace",
            Self::NonAscii => "tld must be ASCII",
            Self::InvalidCharacter => "tld labels may only contain [a-z0-9-]",
            Self::LabelTooLong => "tld label exceeds 63 bytes",
            Self::LeadingOrTrailingHyphen => "tld labels must not start or end with '-'",
            Self::TooLong => "tld exceeds 253 bytes",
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

    #[test]
    fn display_invalid_php_contains_input_and_reason() {
        let e = DomainError::InvalidPhpVersion {
            input: "v8.3".into(),
            reason: PhpVersionErrorReason::UnsupportedPrefix,
        };
        let s = e.to_string();
        assert!(s.contains("v8.3"), "missing input in: {s}");
        assert!(s.contains("php"), "missing reason phrase in: {s}");
    }

    #[test]
    fn display_duplicate_site_contains_name() {
        let e = DomainError::DuplicateSite { name: "foo".into() };
        assert!(e.to_string().contains("foo"));
    }

    #[test]
    fn display_site_not_found_contains_name() {
        let e = DomainError::SiteNotFound { name: "bar".into() };
        assert!(e.to_string().contains("bar"));
    }

    #[test]
    fn error_is_send_sync_clone_eq() {
        fn assert_traits<T: Send + Sync + Clone + Eq>() {}
        assert_traits::<DomainError>();
        assert_traits::<PhpVersionErrorReason>();
        assert_traits::<TldErrorReason>();
        assert_traits::<SiteNameErrorReason>();
        assert_traits::<DomainErrorReason>();
    }

    #[test]
    fn construct_every_error_variant() {
        let _ = DomainError::InvalidPhpVersion {
            input: "x".into(),
            reason: PhpVersionErrorReason::Empty,
        };
        let _ = DomainError::InvalidTld {
            input: "x".into(),
            reason: TldErrorReason::Empty,
        };
        let _ = DomainError::DuplicateSite { name: "x".into() };
        let _ = DomainError::SiteNotFound { name: "x".into() };
        let _ = DomainError::InvalidSiteName {
            name: "x".into(),
            reason: SiteNameErrorReason::Empty,
        };
        let _ = DomainError::InvalidDomain {
            input: "x".into(),
            reason: DomainErrorReason::Empty,
        };
        let _ = DomainError::DuplicateDomain { domain: "x".into() };
        let _ = DomainError::InvalidProxyName {
            name: "x".into(),
            reason: ProxyNameErrorReason::Wildcard,
        };

        for r in [
            PhpVersionErrorReason::Empty,
            PhpVersionErrorReason::MissingMinor,
            PhpVersionErrorReason::NonNumeric,
            PhpVersionErrorReason::UnsupportedPrefix,
            PhpVersionErrorReason::MajorOutOfRange,
            PhpVersionErrorReason::MinorOutOfRange,
        ] {
            assert!(!r.to_string().is_empty());
            let _debug = format!("{r:?}");
        }

        for r in [
            TldErrorReason::Empty,
            TldErrorReason::LeadingOrTrailingDot,
            TldErrorReason::ConsecutiveDots,
            TldErrorReason::ContainsWhitespace,
            TldErrorReason::NonAscii,
            TldErrorReason::InvalidCharacter,
            TldErrorReason::LabelTooLong,
            TldErrorReason::LeadingOrTrailingHyphen,
            TldErrorReason::TooLong,
        ] {
            assert!(!r.to_string().is_empty());
            let _debug = format!("{r:?}");
        }

        for r in [
            SiteNameErrorReason::Empty,
            SiteNameErrorReason::ContainsDot,
            SiteNameErrorReason::InvalidCharacter,
            SiteNameErrorReason::LabelTooLong,
            SiteNameErrorReason::LeadingOrTrailingHyphen,
        ] {
            assert!(!r.to_string().is_empty());
            let _debug = format!("{r:?}");
        }

        for r in [
            DomainErrorReason::Empty,
            DomainErrorReason::EmptyLabel,
            DomainErrorReason::NotUnderTld,
            DomainErrorReason::MisplacedWildcard,
            DomainErrorReason::BareWildcard,
            DomainErrorReason::InvalidCharacter,
            DomainErrorReason::LabelTooLong,
            DomainErrorReason::LeadingOrTrailingHyphen,
            DomainErrorReason::TooLong,
        ] {
            assert!(!r.to_string().is_empty());
            let _debug = format!("{r:?}");
        }

        for r in [
            ProxyNameErrorReason::Wildcard,
            ProxyNameErrorReason::Shape(DomainErrorReason::Empty),
        ] {
            assert!(!r.to_string().is_empty());
            let _debug = format!("{r:?}");
        }
    }
}
