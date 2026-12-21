//! Each client's in-memory model-list cache (ADR-102 MPT-005). Mirrors
//! go/model_cache.go.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::models_parsers::ParsedModelRecord;

/// How long a provider's live model list stays fresh.
pub(crate) const MODEL_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

/// The clock the cache reads: time on a monotonic clock, so a wall-clock
/// change cannot stretch or cut the TTL. Tests replace it.
pub(crate) type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;

/// Holds each provider's last successful live model list, keyed by
/// provider name, base URL and API key (`cache_key` in `models.rs`). It stores the parsed records, before enrichment, so the
/// chain's `raw` and `with_capability` settings apply on every read. Only
/// the catalogue runtime reads it; sends never do.
pub(crate) struct ModelCache {
    now: Clock,
    entries: Mutex<HashMap<String, (Vec<ParsedModelRecord>, Duration)>>,
}

impl Default for ModelCache {
    fn default() -> Self {
        let start = crate::clock::Instant::now();
        Self::with_clock(Arc::new(move || start.elapsed()))
    }
}

impl ModelCache {
    pub(crate) fn with_clock(now: Clock) -> Self {
        Self {
            now,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// The cached records for `key` when they are younger than
    /// `MODEL_CACHE_TTL`.
    pub(crate) fn get(&self, key: &str) -> Option<Vec<ParsedModelRecord>> {
        let now = (self.now)();
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (records, fetched_at) = entries.get(key)?;
        if now.saturating_sub(*fetched_at) >= MODEL_CACHE_TTL {
            return None;
        }
        Some(records.clone())
    }

    /// Stores a successful live list. Failed calls never reach it.
    pub(crate) fn put(&self, key: &str, records: Vec<ParsedModelRecord>) {
        let now = (self.now)();
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_string(), (records, now));
    }
}

// ADR-102 MPT-005: hit within one hour, miss after, failure not cached,
// fresh() bypasses and refills, get served from a fresh cached list. The
// tests move an injected clock and count the requests a std::net mock
// server receives. Mirrors go/model_cache_test.go.
































































































































































































































