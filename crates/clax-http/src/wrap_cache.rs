//! Bounded cache of wrapped HTML pages keyed by (artifact, version, file), least
//! recently used first out once the wrapped pages exceed a byte budget. A file
//! that cannot be wrapped (not UTF-8) is cached as such, so it is not read again
//! to find out. Each entry keeps the root contract its page was stamped with
//! (an artifact's root, which every version's page carries, may change on a
//! publish): a lookup with another stamp is a miss, and its wrap replaces the
//! entry, compared and replaced under one lock. Versions are immutable, so an
//! entry otherwise only becomes stale when its artifact is deleted.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// The daemon's budget for wrapped pages: 32 MiB.
pub const DEFAULT_MAX_BYTES: usize = 32 << 20;
/// What a "not wrappable" entry counts against the budget besides its key.
const NEGATIVE_COST: usize = 64;

type Key = (String, u32, String);

pub struct WrapCache {
    inner: Mutex<Inner>,
    max_bytes: usize,
}

/// A cached wrap: the page (`None`: the file cannot be wrapped) and the root
/// contract it was stamped with.
#[derive(Clone)]
struct Entry {
    contract: String,
    page: Option<Arc<String>>,
}

struct Inner {
    map: HashMap<Key, Entry>,
    /// Least recently used first.
    order: VecDeque<Key>,
    bytes: usize,
    /// The bridge version the cached pages name (see [`WrapCache::follow_bridge`]).
    bridge: String,
}

/// What an entry counts against the budget: its key's bytes, plus the wrapped
/// page, or [`NEGATIVE_COST`] for a page that cannot be wrapped. Its stamp's
/// few bytes are not counted.
fn cost(key: &Key, v: &Option<Arc<String>>) -> usize {
    key.0.len()
        + key.2.len()
        + std::mem::size_of::<u32>()
        + v.as_ref().map_or(NEGATIVE_COST, |s| s.len())
}

impl Inner {
    /// Removes `key`'s entry, if any, and its cost and place in the order.
    fn evict(&mut self, key: &Key) {
        if let Some(e) = self.map.remove(key) {
            self.bytes -= cost(key, &e.page);
            self.order.retain(|k| k != key);
        }
    }

    fn touch(&mut self, key: &Key) {
        if let Some(i) = self.order.iter().position(|k| k == key) {
            let k = self.order.remove(i).expect("position is in range");
            self.order.push_back(k);
        }
    }
}

impl WrapCache {
    /// A cache holding at most `max_bytes` of wrapped pages.
    pub fn new(max_bytes: usize) -> Self {
        WrapCache {
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                order: VecDeque::new(),
                bytes: 0,
                bridge: String::new(),
            }),
            max_bytes,
        }
    }

    /// The cached wrap of `file` in version `n` of `artifact_id` stamped with
    /// root contract `contract`, or `wrap()`'s result (a page stamped with
    /// it), cached in place of any entry stamped otherwise. `Ok(None)` means
    /// the file cannot be wrapped. A page larger than the whole budget is
    /// returned but not cached; older entries are evicted, least recently
    /// used first, to make room. An error is returned and not cached.
    ///
    /// A caller holding a root read before a publish changed it replaces the
    /// newer entry with its own; the next lookup with the current root
    /// replaces it back, so no page outlives its root.
    pub fn get_or_wrap(
        &self,
        artifact_id: &str,
        n: u32,
        file: &str,
        contract: &str,
        wrap: impl FnOnce() -> std::io::Result<Option<String>>,
    ) -> std::io::Result<Option<Arc<String>>> {
        let key = (artifact_id.to_string(), n, file.to_string());
        {
            let mut g = self.inner.lock().unwrap();
            if let Some(e) = g.map.get(&key).filter(|e| e.contract == contract) {
                let page = e.page.clone();
                g.touch(&key);
                return Ok(page);
            }
        }
        let value = wrap()?.map(Arc::new);
        let size = cost(&key, &value);
        let mut g = self.inner.lock().unwrap();
        if let Some(e) = g.map.get(&key).filter(|e| e.contract == contract) {
            // A concurrent caller filled it while we were wrapping.
            let page = e.page.clone();
            g.touch(&key);
            return Ok(page);
        }
        // An entry stamped with another root goes, whatever happens next.
        g.evict(&key);
        if size > self.max_bytes {
            return Ok(value);
        }
        while g.bytes + size > self.max_bytes {
            let Some(old) = g.order.pop_front() else {
                break;
            };
            if let Some(e) = g.map.remove(&old) {
                g.bytes -= cost(&old, &e.page);
            }
        }
        g.bytes += size;
        g.order.push_back(key.clone());
        g.map.insert(
            key,
            Entry {
                contract: contract.to_string(),
                page: value.clone(),
            },
        );
        Ok(value)
    }

    /// Whether a wrap (or a "not wrappable" result) of `file` in version `n` of
    /// `artifact_id` is cached, whatever root it was stamped with.
    pub fn contains(&self, artifact_id: &str, n: u32, file: &str) -> bool {
        let key = (artifact_id.to_string(), n, file.to_string());
        self.inner.lock().unwrap().map.contains_key(&key)
    }

    /// Whether a wrap of `file` in version `n` of `artifact_id` stamped with
    /// root contract `contract` is cached: one [`WrapCache::get_or_wrap`]
    /// with that stamp answers without calling its `wrap`.
    pub fn holds(&self, artifact_id: &str, n: u32, file: &str, contract: &str) -> bool {
        let key = (artifact_id.to_string(), n, file.to_string());
        self.inner
            .lock()
            .unwrap()
            .map
            .get(&key)
            .is_some_and(|e| e.contract == contract)
    }

    /// Drops every cached page when `bridge` is not the bridge version they
    /// were wrapped with, so pages name the current bridge URL. A release
    /// build's version never changes; a debug build's follows the file on
    /// disk (`just dev` rebuilds it under a running daemon).
    pub fn follow_bridge(&self, bridge: &str) {
        let mut g = self.inner.lock().unwrap();
        if g.bridge != bridge {
            g.map.clear();
            g.order.clear();
            g.bytes = 0;
            g.bridge = bridge.to_string();
        }
    }

    /// Bytes the cached entries count against the budget (keys included).
    pub fn bytes(&self) -> usize {
        self.inner.lock().unwrap().bytes
    }

    /// Drops every cached page of every version of `artifact_id`.
    pub fn remove_artifact(&self, artifact_id: &str) {
        let mut g = self.inner.lock().unwrap();
        let mut freed = 0;
        g.map.retain(|k, e| {
            let keep = k.0 != artifact_id;
            if !keep {
                freed += cost(k, &e.page);
            }
            keep
        });
        g.bytes -= freed;
        g.order.retain(|(id, _, _)| id != artifact_id);
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn page(c: &WrapCache, a: &str, f: &str, body: &str) -> Option<String> {
        let body = body.to_string();
        c.get_or_wrap(a, 1, f, "0.3.0", || Ok(Some(body)))
            .unwrap()
            .map(|s| s.to_string())
    }

    #[test]
    fn caches_per_file_and_invalidates_on_remove() {
        let c = WrapCache::new(1024);
        let mut calls = 0;
        for _ in 0..2 {
            let v = c.get_or_wrap("x", 1, "index.html", "0.3.0", || {
                calls += 1;
                Ok(Some("A".into()))
            });
            assert_eq!(v.unwrap().as_deref().map(String::as_str), Some("A"));
        }
        assert_eq!(calls, 1);
        assert_eq!(
            page(&c, "x", "about.html", "B").as_deref(),
            Some("B"),
            "files are cached apart"
        );
        page(&c, "w", "about.html", "W");
        c.remove_artifact("x");
        assert!(!c.contains("x", 1, "index.html") && !c.contains("x", 1, "about.html"));
        assert!(c.contains("w", 1, "about.html"), "other artifacts stay");
        assert_eq!(c.bytes(), "w".len() + "about.html".len() + 4 + 1);
        assert_eq!(page(&c, "x", "about.html", "B2").as_deref(), Some("B2"));
    }

    #[test]
    fn a_page_that_cannot_be_wrapped_is_remembered() {
        let c = WrapCache::new(1024);
        let mut reads = 0;
        for _ in 0..3 {
            let v = c.get_or_wrap("x", 1, "latin1.html", "0.3.0", || {
                reads += 1;
                Ok(None)
            });
            assert!(v.unwrap().is_none());
        }
        assert_eq!(reads, 1);
        let e = c.get_or_wrap("x", 1, "gone.html", "0.3.0", || {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        });
        assert!(e.is_err());
        assert!(!c.contains("x", 1, "gone.html"), "errors are not cached");
    }

    #[test]
    fn a_new_bridge_version_drops_every_page() {
        let c = WrapCache::new(1 << 20);
        c.follow_bridge("aaaaaaaaaaaa");
        c.get_or_wrap("a", 1, "index.html", "0.3.0", || Ok(Some("x".into())))
            .unwrap();
        c.follow_bridge("aaaaaaaaaaaa");
        assert!(c.contains("a", 1, "index.html"), "same version: kept");
        c.follow_bridge("bbbbbbbbbbbb");
        assert!(!c.contains("a", 1, "index.html"), "new version: dropped");
        assert_eq!(c.bytes(), 0);
    }

    #[test]
    fn entries_cost_their_key_too() {
        let c = WrapCache::new(1 << 20);
        page(&c, "a", "index.html", "aaaa");
        let key = "a".len() + "index.html".len() + 4;
        assert_eq!(c.bytes(), key + 4);
        c.get_or_wrap("a", 1, "latin1.html", "0.3.0", || Ok(None))
            .unwrap();
        assert_eq!(
            c.bytes(),
            key + 4 + "a".len() + "latin1.html".len() + 4 + 64
        );
    }

    #[test]
    fn evicts_least_recently_used_pages_past_the_byte_budget() {
        // Each of a, b and c costs 15 bytes of key and 4 of page.
        let c = WrapCache::new(40);
        page(&c, "a", "index.html", "aaaa");
        page(&c, "b", "index.html", "bbbb");
        page(&c, "a", "index.html", "unused: a hit"); // a is now the most recent
        page(&c, "c", "index.html", "cccc");
        assert!(c.contains("a", 1, "index.html") && c.contains("c", 1, "index.html"));
        assert!(
            !c.contains("b", 1, "index.html"),
            "b was least recently used"
        );
        assert_eq!(c.bytes(), 38);
        assert_eq!(
            page(&c, "big", "index.html", "x".repeat(30).as_str()).map(|s| s.len()),
            Some(30)
        );
        assert!(
            !c.contains("big", 1, "index.html"),
            "larger than the budget: served, not cached"
        );
        assert_eq!(c.bytes(), 38);
    }

    /// The wrap of `a`'s index stamped `contract`, as `body` when it is not
    /// cached with that stamp.
    fn stamped(c: &WrapCache, contract: &str, body: &str) -> String {
        let body = body.to_string();
        c.get_or_wrap("a", 1, "index.html", contract, || Ok(Some(body)))
            .unwrap()
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_page_is_served_only_with_the_root_it_was_stamped_with() {
        let c = WrapCache::new(1 << 20);
        assert_eq!(stamped(&c, "0.3.0", "legacy"), "legacy");
        assert_eq!(
            stamped(&c, "0.3.0", "unused"),
            "legacy",
            "the same root hits"
        );
        assert!(c.holds("a", 1, "index.html", "0.3.0"));
        assert!(!c.holds("a", 1, "index.html", "clax@1.0"));
        assert_eq!(
            stamped(&c, "clax@1.0", "rooted"),
            "rooted",
            "another root misses"
        );
        assert_eq!(
            c.bytes(),
            "a".len() + "index.html".len() + 4 + "rooted".len()
        );
        assert_eq!(stamped(&c, "clax@1.0", "unused"), "rooted");
    }

    /// A request that read the artifact's root before a publish changed it
    /// wraps after one that read the new root: its page replaces the newer
    /// one, and the next request with the current root is served its own.
    #[test]
    fn a_page_wrapped_with_a_stale_root_does_not_outlive_it() {
        let c = WrapCache::new(1 << 20);
        // A reads 0.3.0 and misses; before A's wrap is inserted, B, which
        // read clax@1.0, wraps and caches its page.
        let a = c
            .get_or_wrap("a", 1, "index.html", "0.3.0", || {
                assert_eq!(stamped(&c, "clax@1.0", "rooted"), "rooted");
                Ok(Some("legacy".into()))
            })
            .unwrap()
            .unwrap();
        assert_eq!(*a, "legacy", "A is answered with what it wrapped");
        assert!(!c.holds("a", 1, "index.html", "clax@1.0"));
        assert_eq!(
            stamped(&c, "clax@1.0", "rooted again"),
            "rooted again",
            "the current root is never served A's page"
        );
        assert_eq!(stamped(&c, "clax@1.0", "unused"), "rooted again");
        assert_eq!(
            c.bytes(),
            "a".len() + "index.html".len() + 4 + "rooted again".len()
        );
    }
}
