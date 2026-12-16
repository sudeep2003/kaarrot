fn user_tag() -> String {
    let name = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "default".into());
    tag_for(&name)
}

fn tag_for(name: &str) -> String {
    let lower = name.to_lowercase();
    let safe: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if safe == lower && !safe.is_empty() {
        safe
    } else {
        format!("{safe}-{:08x}", fnv1a_32(lower.as_bytes()))
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    })
}

pub fn socket_name() -> String {
    format!("kaarrot.{}.sock", user_tag())
}

#[cfg(test)]
mod tests {
    use super::{fnv1a_32, tag_for};

    #[test]
    fn a_name_the_old_rule_kept_whole_keeps_its_tag() {
        assert_eq!(tag_for("Alice"), "alice");
        assert_eq!(tag_for("build_agent-2"), "build_agent-2");
    }

    #[test]
    fn names_that_differ_outside_plain_ascii_get_different_tags() {
        for (a, b) in [
            ("张三", "李四"),
            ("josé", "josè"),
            ("john.smith", "johnsmith"),
            ("john smith", "johnsmith"),
            ("Иван", "Пётр"),
        ] {
            assert_ne!(tag_for(a), tag_for(b), "{a} and {b} share a pipe");
        }
    }

    #[test]
    fn the_tag_is_case_insensitive_and_pipe_safe() {
        assert_eq!(tag_for("JOSÉ"), tag_for("josé"));
        assert_eq!(tag_for("John.Smith"), tag_for("john.smith"));
        for name in ["张三", "josé", "john.smith", ""] {
            let tag = tag_for(name);
            assert!(!tag.is_empty(), "{name:?}");
            assert!(
                tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "{name:?} -> {tag}"
            );
        }
    }

    #[test]
    fn the_hash_is_standard_fnv_1a() {
        assert_eq!(fnv1a_32(b""), 0x811c_9dc5);
        assert_eq!(fnv1a_32(b"a"), 0xe40c_292c);
        assert_eq!(fnv1a_32(b"foobar"), 0xbf9c_f968);
    }
}
