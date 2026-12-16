use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use crate::port_alloc::candidate_ports;
use crate::ports::{port_held_by_install_root, port_is_free};

const MAX_TRIES: usize = 32;

#[derive(Debug)]
pub struct DbPort {
    default: u16,
    port: AtomicU16,
    settled: AtomicBool,
}

impl DbPort {
    #[must_use]
    pub const fn new(default: u16) -> Self {
        Self {
            default,
            port: AtomicU16::new(default),
            settled: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn get(&self) -> u16 {
        self.port.load(Ordering::Acquire)
    }

    #[must_use]
    pub const fn default_port(&self) -> u16 {
        self.default
    }

    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.settled.load(Ordering::Acquire)
    }

    pub fn settle(&self, port: u16) {
        self.port.store(port, Ordering::Release);
        self.settled.store(true, Ordering::Release);
    }

    pub fn propose(&self, port: u16) {
        self.port.store(port, Ordering::Release);
    }
}

pub fn first_start_port(
    default: u16,
    reserved: &BTreeSet<u16>,
    mut usable: impl FnMut(u16) -> bool,
) -> Option<u16> {
    if usable(default) {
        return Some(default);
    }
    candidate_ports(default.saturating_add(1), reserved)
        .take(MAX_TRIES)
        .find(|&port| usable(port))
}

#[must_use]
pub fn port_is_usable(port: u16, root: Option<&Path>) -> bool {
    port_is_free("127.0.0.1", port)
        || root.is_some_and(|root| port_held_by_install_root("127.0.0.1", port, root).is_some())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn none() -> BTreeSet<u16> {
        BTreeSet::new()
    }

    #[test]
    fn a_free_default_is_kept() {
        assert_eq!(first_start_port(5432, &none(), |_| true), Some(5432));
    }

    #[test]
    fn a_taken_default_moves_to_the_next_free_port() {
        assert_eq!(first_start_port(5432, &none(), |p| p != 5432), Some(5433));
        assert_eq!(first_start_port(3307, &none(), |p| p > 3309), Some(3310));
    }

    #[test]
    fn another_managed_servers_port_is_skipped() {
        let reserved = BTreeSet::from([5433]);
        assert_eq!(first_start_port(5432, &reserved, |p| p != 5432), Some(5434));
    }

    #[test]
    fn the_default_is_tried_first_and_once() {
        let mut tried = Vec::new();
        let chosen = first_start_port(5432, &none(), |p| {
            tried.push(p);
            p == 5434
        });
        assert_eq!(chosen, Some(5434));
        assert_eq!(tried, [5432, 5433, 5434]);
    }

    #[test]
    fn the_search_gives_up_rather_than_walking_the_whole_range() {
        let mut tried = 0;
        assert_eq!(
            first_start_port(5432, &none(), |_| {
                tried += 1;
                false
            }),
            None
        );
        assert_eq!(tried, 1 + MAX_TRIES);
    }

    #[test]
    fn a_port_is_settled_only_when_told() {
        let port = DbPort::new(5432);
        assert_eq!((port.get(), port.is_settled()), (5432, false));
        port.propose(5433);
        assert_eq!((port.get(), port.is_settled()), (5433, false));
        port.settle(5433);
        assert_eq!((port.get(), port.is_settled()), (5433, true));
        assert_eq!(port.default_port(), 5432);
    }

    #[test]
    fn a_held_port_is_not_usable() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!port_is_usable(port, None));
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(!port_is_usable(port, Some(elsewhere.path())));
        drop(listener);
        assert!(port_is_usable(port, None));
    }
}
