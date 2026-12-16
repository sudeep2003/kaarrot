use std::cmp::Ordering;
use std::path::Path;

pub use kaarrot_core::PhpCompatibility;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpRequirement {
    pub declared: Option<String>,
    pub resolved_min: Option<String>,
}

pub async fn read(project_root: &Path) -> PhpRequirement {
    let declared = match tokio::fs::read_to_string(project_root.join("composer.json")).await {
        Ok(text) => declared_php(&text),
        Err(_) => None,
    };
    let platform_check = project_root
        .join("vendor")
        .join("composer")
        .join("platform_check.php");
    let resolved_min = match tokio::fs::read_to_string(&platform_check).await {
        Ok(text) => resolved_min_php(&text),
        Err(_) => None,
    };
    PhpRequirement {
        declared,
        resolved_min,
    }
}

#[must_use]
pub fn declared_php(composer_json: &str) -> Option<String> {
    let doc: serde_json::Value = serde_json::from_str(composer_json).ok()?;
    let php = doc.get("require")?.get("php")?.as_str()?.trim();
    (!php.is_empty()).then(|| php.to_owned())
}

#[must_use]
pub fn resolved_min_php(platform_check: &str) -> Option<String> {
    const NEEDLE: &str = "PHP_VERSION_ID >= ";
    let start = platform_check.find(NEEDLE)? + NEEDLE.len();
    let digits: String = platform_check
        .get(start..)?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let id: u64 = digits.parse().ok()?;
    Some(format!("{}.{}.{}", id / 10_000, (id / 100) % 100, id % 100))
}

#[must_use]
pub fn check(requirement: &PhpRequirement, minor: &str) -> PhpCompatibility {
    let declared_ok = requirement
        .declared
        .as_deref()
        .and_then(|c| constraint_allows_minor(c, minor))
        .unwrap_or(true);
    let resolved_ok = requirement
        .resolved_min
        .as_deref()
        .and_then(|v| minor_reaches(minor, v))
        .unwrap_or(true);

    let warning = match (declared_ok, resolved_ok) {
        (true, true) => None,
        (false, _) => Some(format!(
            "composer.json asks for PHP {}, which PHP {minor} is outside; the site may not run until its dependencies are updated for PHP {minor}.",
            requirement.declared.as_deref().unwrap_or("?")
        )),
        (true, false) => Some(format!(
            "The installed dependencies were resolved for PHP {} or newer (vendor/composer/platform_check.php); under PHP {minor} the site fails that check. Run `composer update` under PHP {minor} to resolve them again.",
            requirement.resolved_min.as_deref().unwrap_or("?")
        )),
    };

    PhpCompatibility {
        php_version: minor.to_owned(),
        compatible: warning.is_none(),
        declared: requirement.declared.clone(),
        resolved_min: requirement.resolved_min.clone(),
        warning,
    }
}

type V = [u64; 4];

fn parse_version(s: &str) -> Option<V> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+', '@']).next().unwrap_or(s);
    let mut out = [0_u64; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 {
            return None;
        }
        if part == "*" || part == "x" || part == "X" {
            break;
        }
        *out.get_mut(n)? = part.parse().ok()?;
        n += 1;
    }
    (n > 0).then_some(out)
}

fn parts_given(s: &str) -> usize {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+', '@']).next().unwrap_or(s);
    s.split('.')
        .take_while(|p| !matches!(*p, "*" | "x" | "X"))
        .count()
}

fn bump(v: V, at: usize) -> V {
    let mut out = [0_u64; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = match i.cmp(&at) {
            Ordering::Less => v.get(i).copied().unwrap_or(0),
            Ordering::Equal => v.get(i).copied().unwrap_or(0) + 1,
            Ordering::Greater => 0,
        };
    }
    out
}

fn next_after(v: V) -> V {
    bump(v, 3)
}

const MAX: V = [u64::MAX, 0, 0, 0];

#[derive(Clone, Copy, Debug)]
struct Range {
    lo: V,
    hi: V,
}

impl Range {
    fn all() -> Self {
        Self {
            lo: [0; 4],
            hi: MAX,
        }
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            lo: self.lo.max(other.lo),
            hi: self.hi.min(other.hi),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.lo.max(other.lo) < self.hi.min(other.hi)
    }
}

fn token_range(token: &str) -> Option<Range> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if token == "*" || token.starts_with("dev-") || token.ends_with("-dev") {
        return Some(Range::all());
    }
    if let Some(rest) = token.strip_prefix('^') {
        let v = parse_version(rest)?;
        let hi = if v.first().copied()? == 0 && parts_given(rest) > 1 {
            bump(v, 1)
        } else {
            bump(v, 0)
        };
        return Some(Range { lo: v, hi });
    }
    if let Some(rest) = token.strip_prefix('~') {
        let v = parse_version(rest)?;
        let given = parts_given(rest).max(2);
        return Some(Range {
            lo: v,
            hi: bump(v, given - 2),
        });
    }
    for (op, len) in [(">=", 2), ("<=", 2), ("!=", 2), ("<>", 2), (">", 1), ("<", 1), ("==", 2), ("=", 1)] {
        if let Some(rest) = token.strip_prefix(op) {
            let v = parse_version(rest)?;
            let _ = len;
            return match op {
                ">=" => Some(Range { lo: v, hi: MAX }),
                ">" => Some(Range {
                    lo: next_after(v),
                    hi: MAX,
                }),
                "<" => Some(Range { lo: [0; 4], hi: v }),
                "<=" => Some(Range {
                    lo: [0; 4],
                    hi: next_after(v),
                }),
                "=" | "==" => Some(exact(rest, v)),
                _ => None,
            };
        }
    }
    let v = parse_version(token)?;
    Some(exact(token, v))
}

fn exact(text: &str, v: V) -> Range {
    let text = text.trim().trim_start_matches(['v', 'V']);
    if text.contains(['*', 'x', 'X']) {
        let given = parts_given(text);
        Range {
            lo: v,
            hi: bump(v, given.saturating_sub(1)),
        }
    } else {
        Range {
            lo: v,
            hi: next_after(v),
        }
    }
}

fn constraint_ranges(constraint: &str) -> Option<Vec<Range>> {
    constraint
        .split("||")
        .flat_map(|alt| alt.split('|'))
        .map(|alt| {
            let alt = alt.trim();
            if alt.is_empty() {
                return None;
            }
            if let Some((lo, hi)) = alt.split_once(" - ") {
                let lo_v = parse_version(lo)?;
                let hi_v = parse_version(hi)?;
                let hi = if parts_given(hi) >= 3 {
                    next_after(hi_v)
                } else {
                    bump(hi_v, parts_given(hi).saturating_sub(1))
                };
                return Some(Range { lo: lo_v, hi });
            }
            let mut range = Range::all();
            for token in alt.split([',', ' ']).filter(|t| !t.trim().is_empty()) {
                range = range.intersect(token_range(token)?);
            }
            Some(range)
        })
        .collect()
}

fn minor_range(minor: &str) -> Option<Range> {
    let v = parse_version(minor)?;
    if parts_given(minor) != 2 {
        return None;
    }
    Some(Range {
        lo: v,
        hi: bump(v, 1),
    })
}

#[must_use]
pub fn constraint_allows_minor(constraint: &str, minor: &str) -> Option<bool> {
    let wanted = minor_range(minor)?;
    let ranges = constraint_ranges(constraint)?;
    Some(ranges.iter().any(|r| r.overlaps(wanted)))
}

fn minor_reaches(minor: &str, resolved_min: &str) -> Option<bool> {
    let wanted = minor_range(minor)?;
    let floor = parse_version(resolved_min)?;
    Some(floor < wanted.hi)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn allows(c: &str, m: &str) -> bool {
        constraint_allows_minor(c, m).unwrap_or_else(|| panic!("{c} not understood"))
    }

    #[test]
    fn caret_and_tilde_follow_composer() {
        assert!(allows("^8.2", "8.2"));
        assert!(allows("^8.2", "8.4"));
        assert!(!allows("^8.2", "8.1"));
        assert!(!allows("^8.2", "9.0"));
        assert!(allows("^8.4.1", "8.4"), "a later patch of 8.4 satisfies ^8.4.1");
        assert!(!allows("^8.4.1", "8.3"));
        assert!(allows("~8.1.0", "8.1"));
        assert!(!allows("~8.1.0", "8.2"));
        assert!(allows("~8.1", "8.3"), "~8.1 is >=8.1 <9");
        assert!(allows("^0.3", "0.3") && !allows("^0.3", "0.4"));
    }

    #[test]
    fn comparators_ranges_and_alternatives() {
        assert!(allows(">=8.1", "8.3"));
        assert!(!allows(">=8.4", "8.3"));
        assert!(allows(">=8.2 <9", "8.2") && !allows(">=8.2 <9", "9.0"));
        assert!(allows(">=8.2,<8.4", "8.3") && !allows(">=8.2,<8.4", "8.4"));
        assert!(allows("8.2.*", "8.2") && !allows("8.2.*", "8.3"));
        assert!(allows("8.*", "8.9"));
        assert!(allows("7.4 || ^8.1", "7.4") && allows("7.4 || ^8.1", "8.3") && !allows("7.4 || ^8.1", "8.0"));
        assert!(allows("8.1 - 8.3", "8.3") && !allows("8.1 - 8.3", "8.4"));
        assert!(allows("<=8.3", "8.3") && !allows("<=8.3", "8.4"));
        assert!(allows(">8.3.0", "8.3"), "8.3.1 is above 8.3.0");
        assert!(allows("*", "8.3"));
    }

    #[test]
    fn an_unreadable_constraint_gives_no_verdict() {
        assert_eq!(constraint_allows_minor("!=8.3", "8.3"), None);
        assert_eq!(constraint_allows_minor("banana", "8.3"), None);
        assert_eq!(constraint_allows_minor("^8.3", "8"), None);
    }

    #[test]
    fn the_declaration_and_the_resolved_minimum_are_read() {
        assert_eq!(
            declared_php(r#"{"name":"x/y","require":{"php":"^8.3","ext-intl":"*"}}"#).as_deref(),
            Some("^8.3")
        );
        assert_eq!(declared_php(r#"{"require":{}}"#), None);
        assert_eq!(declared_php("not json"), None);
        let check = "<?php\n$issues = array();\nif (!(PHP_VERSION_ID >= 80401)) {\n    $issues[] = 'Your Composer dependencies require a PHP version \">= 8.4.1\".';\n}\n";
        assert_eq!(resolved_min_php(check).as_deref(), Some("8.4.1"));
        assert_eq!(resolved_min_php("<?php // no version test"), None);
    }

    #[test]
    fn a_pin_below_the_resolved_minimum_warns_even_when_declared_ok() {
        let req = PhpRequirement {
            declared: Some("^8.3".into()),
            resolved_min: Some("8.4.1".into()),
        };
        let r = check(&req, "8.3");
        assert!(!r.compatible);
        assert!(r.warning.as_deref().unwrap().contains("8.4.1"), "{r:?}");
        assert!(check(&req, "8.4").compatible);
        assert!(check(&req, "8.5").compatible);
    }

    #[test]
    fn a_pin_outside_the_declaration_warns() {
        let req = PhpRequirement {
            declared: Some(">=8.4".into()),
            resolved_min: None,
        };
        let r = check(&req, "8.3");
        assert!(!r.compatible);
        assert!(r.warning.as_deref().unwrap().contains(">=8.4"), "{r:?}");
        assert_eq!(r.declared.as_deref(), Some(">=8.4"));
    }

    #[test]
    fn nothing_stated_is_compatible() {
        let r = check(&PhpRequirement::default(), "8.3");
        assert!(r.compatible && r.warning.is_none());
        assert_eq!(r.php_version, "8.3");
    }

    #[tokio::test]
    async fn requirements_are_read_from_the_project_folder() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read(tmp.path()).await, PhpRequirement::default());
        std::fs::write(tmp.path().join("composer.json"), r#"{"require":{"php":"^8.2"}}"#).unwrap();
        let vendor = tmp.path().join("vendor").join("composer");
        std::fs::create_dir_all(&vendor).unwrap();
        std::fs::write(vendor.join("platform_check.php"), "<?php if (!(PHP_VERSION_ID >= 80200)) {}").unwrap();
        assert_eq!(
            read(tmp.path()).await,
            PhpRequirement {
                declared: Some("^8.2".into()),
                resolved_min: Some("8.2.0".into())
            }
        );
    }
}
