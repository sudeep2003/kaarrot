use std::collections::HashMap;

use super::routable::{effective_domains, Domain};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteClaim {
    site: String,
    apex: Domain,
    effective: Vec<Domain>,
}

impl SiteClaim {
    #[must_use]
    pub fn new(site: &str, extra: &[Domain]) -> Self {
        Self {
            site: site.to_owned(),
            apex: Domain::apex(site),
            effective: effective_domains(site, extra, &[]),
        }
    }

    #[must_use]
    pub fn site(&self) -> &str {
        &self.site
    }

    #[must_use]
    pub fn effective(&self) -> &[Domain] {
        &self.effective
    }

    fn is_implicit(&self, domain: &Domain) -> bool {
        *domain == self.apex
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainConflict {
    pub domain: Domain,
    pub site: String,
    pub holder_is_apex: bool,
}

#[must_use]
pub fn conflicts_against(candidate: &SiteClaim, existing: &[SiteClaim]) -> Vec<DomainConflict> {
    let mut out = Vec::new();
    for wanted in candidate.effective() {
        for other in existing {
            if other.site == candidate.site {
                continue;
            }
            if other.effective.contains(wanted) {
                out.push(DomainConflict {
                    domain: wanted.clone(),
                    site: other.site.clone(),
                    holder_is_apex: other.is_implicit(wanted),
                });
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainCollision {
    pub domain: Domain,
    pub winner: String,
    pub losers: Vec<String>,
}

#[must_use]
pub fn collisions(claims: &[SiteClaim]) -> Vec<DomainCollision> {
    let mut wanted: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, claim) in claims.iter().enumerate() {
        for d in claim.effective() {
            wanted.entry(d.as_str()).or_default().push(idx);
        }
    }

    let mut out: Vec<DomainCollision> = Vec::new();
    for (key, idxs) in wanted {
        if idxs.len() < 2 {
            continue;
        }
        let Some(domain) = idxs
            .first()
            .and_then(|&i| claims.get(i))
            .and_then(|c| c.effective().iter().find(|d| d.as_str() == key))
            .cloned()
        else {
            continue;
        };

        let winner_idx = idxs
            .iter()
            .copied()
            .find(|&i| claims.get(i).is_some_and(|c| !c.is_implicit(&domain)))
            .or_else(|| idxs.first().copied());
        let Some(winner_idx) = winner_idx else {
            continue;
        };
        let Some(winner) = claims.get(winner_idx).map(|c| c.site.clone()) else {
            continue;
        };
        let losers: Vec<String> = idxs
            .iter()
            .filter(|&&i| i != winner_idx)
            .filter_map(|&i| claims.get(i).map(|c| c.site.clone()))
            .collect();
        if losers.is_empty() {
            continue;
        }
        out.push(DomainCollision {
            domain,
            winner,
            losers,
        });
    }
    out.sort_by(|a, b| a.domain.cmp(&b.domain));
    out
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

    fn claim(site: &str, extra: &[&str]) -> SiteClaim {
        let extra: Vec<Domain> = extra.iter().map(|s| d(s)).collect();
        SiteClaim::new(site, &extra)
    }

    #[test]
    fn a_plain_site_claims_only_its_apex() {
        let c = claim("shop", &[]);
        assert_eq!(c.effective(), &[d("shop")]);
    }

    #[test]
    fn extras_follow_the_apex_in_order() {
        let c = claim("shop", &["www.shop", "*.shop", "acme-corp"]);
        assert_eq!(
            c.effective(),
            &[d("shop"), d("www.shop"), d("*.shop"), d("acme-corp")]
        );
    }

    #[test]
    fn unrelated_sites_do_not_conflict() {
        let a = claim("shop", &["www.shop"]);
        let b = claim("blog", &["www.blog"]);
        assert!(conflicts_against(&b, &[a]).is_empty());
    }

    #[test]
    fn two_explicit_claims_on_one_name_conflict() {
        let a = claim("shop", &["acme-corp"]);
        let b = claim("blog", &["acme-corp"]);
        let found = conflicts_against(&b, &[a]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].domain, d("acme-corp"));
        assert_eq!(found[0].site, "shop");
        assert!(!found[0].holder_is_apex);
    }

    #[test]
    fn claiming_another_sites_apex_is_refused_not_resolved() {
        let blog = claim("blog", &[]);
        let shop = claim("shop", &["blog"]);
        let found = conflicts_against(&shop, &[blog]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].site, "blog");
        assert!(
            found[0].holder_is_apex,
            "the caller needs to say *why* this one is refused"
        );
    }

    #[test]
    fn a_renamed_apex_conflicts_with_an_existing_alias() {
        let shop = claim("shop", &["acme-corp"]);
        let renamed = claim("acme-corp", &[]);
        let found = conflicts_against(&renamed, &[shop]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].domain, d("acme-corp"));
        assert_eq!(found[0].site, "shop");
    }

    #[test]
    fn a_wildcard_and_an_exact_subdomain_are_different_names() {
        let a = claim("shop", &["*.shop"]);
        let b = claim("api", &["api.shop"]);
        assert!(conflicts_against(&b, &[a]).is_empty());
    }

    #[test]
    fn two_identical_wildcards_conflict() {
        let a = claim("shop", &["*.acme-corp"]);
        let b = claim("blog", &["*.acme-corp"]);
        assert_eq!(conflicts_against(&b, &[a]).len(), 1);
    }

    #[test]
    fn a_site_never_conflicts_with_itself() {
        let shop = claim("shop", &["www.shop"]);
        assert!(conflicts_against(&shop, std::slice::from_ref(&shop)).is_empty());
    }

    #[test]
    fn collisions_is_empty_for_a_well_formed_set() {
        let claims = vec![claim("shop", &["www.shop"]), claim("blog", &["*.blog"])];
        assert!(collisions(&claims).is_empty());
    }

    #[test]
    fn collisions_break_an_explicit_tie_in_claim_order() {
        let claims = vec![claim("shop", &["acme-corp"]), claim("blog", &["acme-corp"])];
        let found = collisions(&claims);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].winner, "shop");
        assert_eq!(found[0].losers, vec!["blog".to_owned()]);
    }

    #[test]
    fn collisions_let_an_explicit_claim_beat_an_earlier_apex() {
        let claims = vec![claim("blog", &[]), claim("shop", &["blog"])];
        let found = collisions(&claims);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].domain, d("blog"));
        assert_eq!(found[0].winner, "shop");
        assert_eq!(found[0].losers, vec!["blog".to_owned()]);
    }

    #[test]
    fn collisions_report_every_loser_of_a_three_way_claim() {
        let claims = vec![
            claim("a", &["shared"]),
            claim("b", &["shared"]),
            claim("c", &["shared"]),
        ];
        let found = collisions(&claims);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].winner, "a");
        assert_eq!(found[0].losers, vec!["b".to_owned(), "c".to_owned()]);
    }

    #[test]
    fn collisions_are_ordered_by_domain() {
        let claims = vec![
            claim("a", &["zeta", "alpha", "mid"]),
            claim("b", &["zeta", "alpha", "mid"]),
        ];
        let found = collisions(&claims);
        let domains: Vec<&str> = found.iter().map(|c| c.domain.as_str()).collect();
        assert_eq!(domains, vec!["alpha", "mid", "zeta"]);
    }
}
