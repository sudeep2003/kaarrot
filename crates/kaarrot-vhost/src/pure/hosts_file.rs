pub const MARKER: &str = "# kaarrot";

const LOOPBACK: &str = "127.0.0.1";

#[must_use]
pub fn is_wildcard(hostname: &str) -> bool {
    hostname.trim_start().starts_with("*.")
}

#[must_use]
pub fn resolvable(hostnames: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::with_capacity(hostnames.len());
    for name in hostnames {
        let name = name.trim();
        if name.is_empty() || is_wildcard(name) || out.contains(&name) {
            continue;
        }
        out.push(name);
    }
    out
}

fn entry(hostname: &str) -> String {
    format!("{LOOPBACK}\t{hostname}\t{MARKER}")
}

#[must_use]
pub fn with_entries(content: &str, hostnames: &[String]) -> String {
    let mut out = content.to_owned();
    for hostname in resolvable(hostnames) {
        let line = entry(hostname);
        if out.lines().any(|l| l.trim() == line) {
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[must_use]
pub fn without_entries(content: &str, hostnames: &[String]) -> String {
    let targets = resolvable(hostnames);
    if targets.is_empty() {
        return content.to_owned();
    }
    let kept: Vec<&str> = content
        .lines()
        .filter(|line| {
            !(line.contains(MARKER)
                && line
                    .split_whitespace()
                    .any(|tok| targets.contains(&tok)))
        })
        .collect();
    format!("{}\n", kept.join("\n"))
}

#[must_use]
pub fn without_all_managed(content: &str) -> (String, usize) {
    let mut removed = 0;
    let kept: Vec<&str> = content
        .lines()
        .filter(|line| {
            let managed = is_managed_line(line);
            removed += usize::from(managed);
            !managed
        })
        .collect();
    if removed == 0 {
        return (content.to_owned(), 0);
    }
    (format!("{}\n", kept.join("\n")), removed)
}

#[must_use]
pub fn managed_names(content: &str) -> Vec<String> {
    content
        .lines()
        .filter(|line| is_managed_line(line))
        .filter_map(|line| line.split_whitespace().nth(1))
        .map(str::to_owned)
        .collect()
}

fn is_managed_line(line: &str) -> bool {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    matches!(tokens.as_slice(), [address, _name, marker @ ..]
        if *address == LOOPBACK && marker.join(" ") == MARKER)
}

#[must_use]
pub fn replace_entries(content: &str, old: &[String], new: &[String]) -> String {
    with_entries(&without_entries(content, old), new)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const STOCK: &str = "# Copyright (c) 1993-2009 Microsoft Corp.\n127.0.0.1\tlocalhost\n";

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn wildcards_are_not_hostnames_a_file_can_hold() {
        assert!(is_wildcard("*.shop.test"));
        assert!(!is_wildcard("shop.test"));
        assert!(!is_wildcard("www.shop.test"));
    }

    #[test]
    fn with_entries_writes_every_exact_name_and_no_wildcard() {
        let out = with_entries(
            STOCK,
            &names(&["shop.test", "www.shop.test", "*.shop.test"]),
        );
        assert!(out.contains("127.0.0.1\tshop.test\t# kaarrot"));
        assert!(out.contains("127.0.0.1\twww.shop.test\t# kaarrot"));
        assert!(
            !out.contains("*.shop.test"),
            "a hosts file cannot express a wildcard; writing one is a lie"
        );
    }

    #[test]
    fn with_entries_is_idempotent() {
        let once = with_entries(STOCK, &names(&["shop.test", "www.shop.test"]));
        let twice = with_entries(&once, &names(&["shop.test", "www.shop.test"]));
        assert_eq!(once, twice);
    }

    #[test]
    fn with_entries_appends_a_missing_trailing_newline_first() {
        let out = with_entries("127.0.0.1\tlocalhost", &names(&["shop.test"]));
        assert!(out.contains("localhost\n127.0.0.1\tshop.test"));
    }

    #[test]
    fn with_entries_dedupes_a_repeated_request() {
        let out = with_entries(STOCK, &names(&["shop.test", "shop.test"]));
        assert_eq!(out.matches("\tshop.test\t").count(), 1);
    }

    #[test]
    fn without_entries_removes_every_named_managed_line() {
        let full = with_entries(STOCK, &names(&["shop.test", "www.shop.test"]));
        let out = without_entries(&full, &names(&["shop.test", "www.shop.test"]));
        assert!(!out.contains("shop.test"));
        assert!(out.contains("localhost"));
    }

    #[test]
    fn without_entries_never_touches_an_unmarked_line() {
        let hand_written = "127.0.0.1\tshop.test\n";
        let out = without_entries(hand_written, &names(&["shop.test"]));
        assert!(out.contains("127.0.0.1\tshop.test"));
    }

    #[test]
    fn without_entries_leaves_other_projects_alone() {
        let full = with_entries(STOCK, &names(&["shop.test", "blog.test"]));
        let out = without_entries(&full, &names(&["shop.test"]));
        assert!(!out.contains("shop.test"));
        assert!(out.contains("blog.test"));
    }

    #[test]
    fn without_entries_matches_whole_hostnames_only() {
        let full = with_entries(STOCK, &names(&["shop.test"]));
        let out = without_entries(&full, &names(&["hop.test"]));
        assert!(out.contains("shop.test"));
    }

    #[test]
    fn without_entries_is_a_no_op_when_only_wildcards_are_named() {
        let full = with_entries(STOCK, &names(&["shop.test"]));
        assert_eq!(without_entries(&full, &names(&["*.shop.test"])), full);
    }

    #[test]
    fn replace_entries_settles_a_partial_rename() {
        let before = with_entries(
            STOCK,
            &names(&["shop.test", "www.shop.test", "old-alias.test"]),
        );
        let after = replace_entries(
            &before,
            &names(&["shop.test", "www.shop.test", "old-alias.test"]),
            &names(&["store.test", "www.shop.test"]),
        );
        assert!(!after.contains("old-alias.test"));
        assert!(!after.contains("\tshop.test\t"));
        assert!(after.contains("\tstore.test\t"));
        assert_eq!(after.matches("\twww.shop.test\t").count(), 1);
        assert!(after.contains("localhost"));
    }

    #[test]
    fn replace_entries_converges_on_a_fresh_write() {
        let before = with_entries(STOCK, &names(&["shop.test"]));
        let replaced = replace_entries(&before, &names(&["shop.test"]), &names(&["store.test"]));
        let fresh = with_entries(STOCK, &names(&["store.test"]));
        assert_eq!(replaced.trim_end(), fresh.trim_end());
    }

    #[test]
    fn uninstalling_removes_every_managed_line_and_nothing_else() {
        let with_sites = with_entries(STOCK, &names(&["shop.test", "www.shop.test", "blog.test"]));
        let users_own = format!(
            "{with_sites}127.0.0.1\tshop.test\n# kaarrot sites live below\n10.0.0.5\tnas.test\t# kaarrot\n"
        );

        let (cleaned, removed) = without_all_managed(&users_own);
        assert_eq!(removed, 3);
        assert_eq!(
            cleaned,
            format!("{STOCK}127.0.0.1\tshop.test\n# kaarrot sites live below\n10.0.0.5\tnas.test\t# kaarrot\n")
        );

        assert_eq!(without_all_managed(STOCK), (STOCK.to_owned(), 0));
    }
}
