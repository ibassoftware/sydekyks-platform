//! Only sanitized, app-free capability descriptions are reusable. Customer files,
//! model replies, upload URLs and supplier credentials never enter this cache.
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(15 * 60);
const CAPACITY: usize = 256;
#[derive(Default)]
pub struct DiscoveryCache(Mutex<HashMap<[u8; 32], (Instant, String)>>);

impl DiscoveryCache {
    fn key(session: &str, query: &str) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"app-free-discovery/v1\0");
        hash.update(session.as_bytes());
        hash.update([0]);
        hash.update(
            query
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .as_bytes(),
        );
        hash.finalize().into()
    }
    pub fn get(&self, session: &str, query: &str) -> Option<String> {
        let cache = self.0.lock().ok()?;
        let (stored, text) = cache.get(&Self::key(session, query))?;
        (stored.elapsed() < TTL).then(|| text.clone())
    }
    pub fn insert(&self, session: &str, query: &str, text: &str) {
        let Ok(mut cache) = self.0.lock() else { return };
        cache.retain(|_, (at, _)| at.elapsed() < TTL);
        if cache.len() >= CAPACITY
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.0)
                .map(|(key, _)| *key)
        {
            cache.remove(&oldest);
        }
        cache.insert(Self::key(session, query), (Instant::now(), text.into()));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_results_are_session_scoped_and_expire() {
        let c = DiscoveryCache::default();
        c.insert("a", "Read a file", "analysis");
        assert_eq!(c.get("a", "  read  A FILE").as_deref(), Some("analysis"));
        assert!(c.get("b", "Read a file").is_none());
        c.0.lock()
            .unwrap()
            .get_mut(&DiscoveryCache::key("a", "Read a file"))
            .unwrap()
            .0 = Instant::now() - TTL;
        assert!(c.get("a", "Read a file").is_none());
    }
}
