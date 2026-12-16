use rand::distr::{Alphanumeric, SampleString};

pub fn generate_wp_salt() -> String {
    Alphanumeric.sample_string(&mut rand::rng(), 64)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn wp_salts_are_unique_and_valid() {
        let a = generate_wp_salt();
        let b = generate_wp_salt();
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert_eq!(b.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(b.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
