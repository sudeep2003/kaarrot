use super::error::{DomainError, DomainErrorReason};

const MAX_NAME_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Domain {
    sub: String,
}

impl Domain {
    #[must_use]
    pub fn apex(name: &str) -> Self {
        Self {
            sub: name.to_ascii_lowercase(),
        }
    }

    pub fn parse(fqdn: &str, tld: &str) -> Result<Self, DomainError> {
        let lowered = fqdn.to_ascii_lowercase();
        let trimmed = lowered.strip_suffix('.').unwrap_or(&lowered);
        let tld = tld.to_ascii_lowercase();

        if trimmed.is_empty() {
            return Err(err(fqdn, DomainErrorReason::Empty));
        }
        if trimmed.len() > MAX_NAME_BYTES {
            return Err(err(fqdn, DomainErrorReason::TooLong));
        }
        if trimmed == tld {
            return Err(err(fqdn, DomainErrorReason::NotUnderTld));
        }
        let dotted = format!(".{tld}");
        let sub = trimmed
            .strip_suffix(&dotted)
            .ok_or_else(|| err(fqdn, DomainErrorReason::NotUnderTld))?;

        Self::parse_subpart(sub).map_err(|e| match e {
            DomainError::InvalidDomain { reason, .. } => err(fqdn, reason),
            other => other,
        })
    }

    pub fn parse_subpart(sub: &str) -> Result<Self, DomainError> {
        validate_subpart(sub).map(|s| Self { sub: s })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.sub
    }

    #[must_use]
    pub fn is_wildcard(&self) -> bool {
        self.sub.starts_with("*.")
    }

    #[must_use]
    pub fn to_fqdn(&self, tld: &str) -> String {
        format!("{}.{}", self.sub, tld)
    }
}

fn err(input: &str, reason: DomainErrorReason) -> DomainError {
    DomainError::InvalidDomain {
        input: input.to_owned(),
        reason,
    }
}

fn validate_subpart(raw: &str) -> Result<String, DomainError> {
    validate_steps(raw).map_err(|reason| err(raw, reason))
}

fn validate_steps(raw: &str) -> Result<String, DomainErrorReason> {
    if raw.is_empty() {
        return Err(DomainErrorReason::Empty);
    }
    if raw.bytes().any(|b| !b.is_ascii()) {
        return Err(DomainErrorReason::InvalidCharacter);
    }
    if raw.len() > MAX_NAME_BYTES {
        return Err(DomainErrorReason::TooLong);
    }

    let lowered = raw.to_ascii_lowercase();
    let labels: Vec<&str> = lowered.split('.').collect();
    for (i, label) in labels.iter().enumerate() {
        if label.is_empty() {
            return Err(DomainErrorReason::EmptyLabel);
        }
        if label.contains('*') {
            if *label != "*" {
                return Err(DomainErrorReason::MisplacedWildcard);
            }
            if i != 0 {
                return Err(DomainErrorReason::MisplacedWildcard);
            }
            if labels.len() == 1 {
                return Err(DomainErrorReason::BareWildcard);
            }
            continue;
        }
        validate_label(label)?;
    }
    Ok(lowered)
}

fn validate_label(label: &str) -> Result<(), DomainErrorReason> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(DomainErrorReason::LabelTooLong);
    }
    for &b in label.as_bytes() {
        let ok = b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if !ok {
            return Err(DomainErrorReason::InvalidCharacter);
        }
    }
    if label.starts_with('-') || label.ends_with('-') {
        return Err(DomainErrorReason::LeadingOrTrailingHyphen);
    }
    Ok(())
}

#[must_use]
pub fn effective_domains(name: &str, added: &[Domain], suppressed: &[Domain]) -> Vec<Domain> {
    let apex = Domain::apex(name);
    let mut out: Vec<Domain> = Vec::with_capacity(added.len() + 1);

    if !suppressed.contains(&apex) {
        out.push(apex.clone());
    }
    for d in added {
        if !out.contains(d) {
            out.push(d.clone());
        }
    }

    if !out.iter().any(|d| !d.is_wildcard()) {
        out.insert(0, apex);
    }
    out
}

#[must_use]
pub fn choose_primary(name: &str, effective: &[Domain], stored: Option<&Domain>) -> Domain {
    if let Some(p) = stored {
        if !p.is_wildcard() && effective.contains(p) {
            return p.clone();
        }
    }
    let apex = Domain::apex(name);
    if effective.contains(&apex) {
        return apex;
    }
    effective
        .iter()
        .find(|d| !d.is_wildcard())
        .cloned()
        .unwrap_or(apex)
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

    fn d(sub: &str) -> Domain {
        Domain::parse_subpart(sub).unwrap()
    }

    #[test]
    fn parse_subpart_accepts_valid() {
        for s in ["foo", "api.foo", "*.foo", "*.api.foo", "a-b.c-d", "x1.y2"] {
            assert!(Domain::parse_subpart(s).is_ok(), "should accept {s:?}");
        }
    }

    #[test]
    fn parse_subpart_lowercases() {
        assert_eq!(
            Domain::parse_subpart("API.Foo").unwrap().as_str(),
            "api.foo"
        );
    }

    #[test]
    fn parse_subpart_rejects_each_reason() {
        use DomainErrorReason::*;
        let cases: &[(&str, DomainErrorReason)] = &[
            ("", Empty),
            (".foo", EmptyLabel),
            ("foo.", EmptyLabel),
            ("a..b", EmptyLabel),
            ("*", BareWildcard),
            ("foo.*", MisplacedWildcard),
            ("*.*.foo", MisplacedWildcard),
            ("a*b.foo", MisplacedWildcard),
            ("*x.foo", MisplacedWildcard),
            ("foo_bar", InvalidCharacter),
            ("fö.foo", InvalidCharacter),
            ("-foo.bar", LeadingOrTrailingHyphen),
            ("foo-.bar", LeadingOrTrailingHyphen),
        ];
        for (input, expected) in cases {
            match Domain::parse_subpart(input) {
                Err(DomainError::InvalidDomain { reason, .. }) => {
                    assert_eq!(reason, *expected, "input {input:?}");
                }
                other => panic!("input {input:?}: expected {expected:?}, got {other:?}"),
            }
        }

        let long_label = format!("{}.foo", "a".repeat(64));
        match Domain::parse_subpart(&long_label) {
            Err(DomainError::InvalidDomain {
                reason: LabelTooLong,
                ..
            }) => {}
            other => panic!("LabelTooLong expected, got {other:?}"),
        }
    }

    #[test]
    fn parse_fqdn_strips_tld_and_trailing_dot() {
        assert_eq!(
            Domain::parse("api.foo.test", "test").unwrap().as_str(),
            "api.foo"
        );
        assert_eq!(
            Domain::parse("API.Foo.Test.", "test").unwrap().as_str(),
            "api.foo"
        );
        assert_eq!(
            Domain::parse("*.foo.test", "test").unwrap().as_str(),
            "*.foo"
        );
    }

    #[test]
    fn parse_fqdn_rejects_wrong_or_bare_tld() {
        for bad in ["foo.example", "test", "test."] {
            match Domain::parse(bad, "test") {
                Err(DomainError::InvalidDomain {
                    reason: DomainErrorReason::NotUnderTld,
                    ..
                }) => {}
                other => panic!("input {bad:?}: expected NotUnderTld, got {other:?}"),
            }
        }
    }

    #[test]
    fn parse_fqdn_supports_multi_label_tld() {
        assert_eq!(
            Domain::parse("api.foo.dev.local", "dev.local")
                .unwrap()
                .as_str(),
            "api.foo"
        );
    }

    #[test]
    fn parse_rejects_fqdn_over_name_cap_even_when_subpart_fits() {
        let label = "a".repeat(63);
        let sub = format!("{label}.{label}.{label}.{}", "b".repeat(58));
        assert!(Domain::parse_subpart(&sub).is_ok());
        match Domain::parse(&format!("{sub}.test"), "test") {
            Err(DomainError::InvalidDomain {
                reason: DomainErrorReason::TooLong,
                ..
            }) => {}
            other => panic!("expected TooLong for an over-253-byte FQDN, got {other:?}"),
        }
    }

    #[test]
    fn is_wildcard_and_fqdn() {
        assert!(d("*.foo").is_wildcard());
        assert!(!d("api.foo").is_wildcard());
        assert_eq!(d("api.foo").to_fqdn("test"), "api.foo.test");
        assert_eq!(d("*.foo").to_fqdn("test"), "*.foo.test");
    }

    #[test]
    fn effective_default_is_apex_only() {
        let eff = effective_domains("foo", &[], &[]);
        assert_eq!(eff, vec![Domain::apex("foo")]);
    }

    #[test]
    fn effective_adds_in_order_deduped() {
        let added = vec![d("corp"), d("*.foo"), d("corp")];
        let eff = effective_domains("foo", &added, &[]);
        assert_eq!(eff, vec![d("foo"), d("corp"), d("*.foo")]);
    }

    #[test]
    fn effective_suppresses_apex() {
        let eff = effective_domains("foo", &[d("corp")], &[d("foo")]);
        assert_eq!(eff, vec![d("corp")]);
    }

    #[test]
    fn effective_zero_exact_restores_apex() {
        let eff = effective_domains("foo", &[d("*.foo")], &[d("foo")]);
        assert_eq!(eff, vec![d("foo"), d("*.foo")]);
    }

    #[test]
    fn choose_primary_prefers_stored_exact() {
        let eff = vec![d("foo"), d("corp")];
        assert_eq!(choose_primary("foo", &eff, Some(&d("corp"))), d("corp"));
    }

    #[test]
    fn choose_primary_rejects_wildcard_stored_falls_back_to_apex() {
        let eff = vec![d("foo"), d("*.foo")];
        assert_eq!(choose_primary("foo", &eff, Some(&d("*.foo"))), d("foo"));
    }

    #[test]
    fn choose_primary_falls_back_to_first_exact_when_apex_absent() {
        let eff = vec![d("*.foo"), d("corp"), d("shop")];
        assert_eq!(choose_primary("foo", &eff, None), d("corp"));
    }
}
