//! V1 counts one local retrieval and, independently, an optional provider response.
//! Never retain prompts, paths, raw reports or native identifiers in this record.
use super::{Pack, PACK_VERSION};
use std::time::{Duration, Instant};

pub(super) const SCHEMA_VERSION: u16 = 1;

/// A result-cache lookup, not an index match, chat delta or provider cache read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalCache {
    Bypassed,
    Miss,
    Hit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LocalRetrieval {
    pub(super) elapsed: Duration,
    pub(super) cache: LocalCache,
    pub(super) result_count: usize,
    pub(super) result_bytes: usize,
}

impl LocalRetrieval {
    pub(super) fn between(
        start: Instant,
        end: Instant,
        cache: LocalCache,
        result_count: usize,
        result_bytes: usize,
    ) -> Option<Self> {
        Some(Self {
            elapsed: end.checked_duration_since(start)?,
            cache,
            result_count,
            result_bytes,
        })
    }

    /// Count only emitted UTF-8 path and body bytes, using the pack budget's units.
    pub(super) fn for_pack(
        start: Instant,
        end: Instant,
        cache: LocalCache,
        pack: &Pack,
    ) -> Option<Self> {
        if pack.version != PACK_VERSION {
            return None;
        }
        let bytes = pack.entries.iter().try_fold(0usize, |sum, entry| {
            sum.checked_add(entry.path.len())?
                .checked_add(entry.body.len())
        })?;
        Self::between(start, end, cache, pack.entries.len(), bytes)
    }
}

/// One correlated, completed response with inclusive input/output totals and
/// disjoint cache reads/writes. The adapter must verify provenance first:
/// a fixture, CLI default, cumulative thread snapshot or local estimate cannot
/// establish a provider measurement. No provider adapter is installed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProviderUsage {
    input_tokens: u64,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: u64,
    reasoning_output_tokens: Option<u64>,
    total_tokens: u64,
}

impl ProviderUsage {
    pub(super) fn from_report(
        input_tokens: u64,
        cached_input_tokens: Option<u64>,
        cache_write_input_tokens: Option<u64>,
        output_tokens: u64,
        reasoning_output_tokens: Option<u64>,
        total_tokens: u64,
    ) -> Option<Self> {
        // Match the host's safe integer ceiling. Missing subsets are unknown,
        // not zero. Only constrain the sum when both subsets are present.
        const SAFE: u64 = (1 << 53) - 1;
        if total_tokens > SAFE
            || input_tokens.checked_add(output_tokens)? != total_tokens
            || cached_input_tokens.is_some_and(|n| n > input_tokens)
            || cache_write_input_tokens.is_some_and(|n| n > input_tokens)
            || reasoning_output_tokens.is_some_and(|n| n > output_tokens)
        {
            return None;
        }
        if let (Some(read), Some(write)) = (cached_input_tokens, cache_write_input_tokens) {
            if read.checked_add(write)? > input_tokens {
                return None;
            }
        }
        Some(Self {
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
            reasoning_output_tokens,
            total_tokens,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Evidence {
    pub(super) schema_version: u16,
    pub(super) local: LocalRetrieval,
    pub(super) provider: Option<ProviderUsage>,
}

impl Evidence {
    pub(super) fn local_only(local: LocalRetrieval) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            local,
            provider: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_hit_never_implies_provider_usage_or_latency() {
        let start = Instant::now();
        let elapsed = Duration::from_nanos(421);
        let end = start + elapsed;
        for cache in [LocalCache::Hit, LocalCache::Miss, LocalCache::Bypassed] {
            let local = LocalRetrieval::between(start, end, cache, 2, 310).unwrap();
            let record = Evidence::local_only(local);
            assert_eq!(record.schema_version, 1);
            assert_eq!(record.local.elapsed, elapsed);
            assert_eq!(record.local.cache, cache);
            assert!(record.provider.is_none());
        }
        assert!(LocalRetrieval::between(end, start, LocalCache::Hit, 2, 310).is_none());
    }

    #[test]
    fn pack_measurement_counts_bytes_without_copying_content() {
        use super::super::{Scope, SnapshotBuilder};
        let path = "src/example.rs";
        let body = "fn anchor() { /* tiếng Việt */ }";
        let grant = Scope::new("workspace-a", 1, &[path]).unwrap();
        let mut builder = SnapshotBuilder::new(grant.clone(), 1);
        assert!(builder.upsert(path, body));
        let snapshot = builder.freeze();
        let start = Instant::now();
        let mut pack = snapshot.pack(&grant, 1, "anchor", 8, 128).unwrap();
        let sample = LocalRetrieval::for_pack(start, start, LocalCache::Bypassed, &pack).unwrap();
        assert_eq!(sample.elapsed, Duration::ZERO);
        assert_eq!(sample.result_count, 1);
        assert_eq!(sample.result_bytes, path.len() + body.len());
        pack.version = 0;
        assert!(LocalRetrieval::for_pack(start, start, LocalCache::Bypassed, &pack).is_none());
    }

    #[test]
    fn missing_counters_are_not_zero_and_subsets_are_not_extra_totals() {
        let report = ProviderUsage::from_report;
        let missing = report(10, None, None, 4, None, 14).unwrap();
        let zeros = report(10, Some(0), Some(0), 4, Some(0), 14).unwrap();
        assert_ne!(missing, zeros);
        let measured = report(10, Some(7), Some(3), 4, Some(2), 14).unwrap();
        let now = Instant::now();
        let local = LocalRetrieval::between(now, now, LocalCache::Miss, 0, 0).unwrap();
        let mut record = Evidence::local_only(local);
        record.provider = Some(measured);
        assert_eq!(record.provider.unwrap().total_tokens, 14);
        assert_eq!(record.local.cache, LocalCache::Miss);
    }

    #[test]
    fn reject_conflicting_unsafe_or_overflowing_counters() {
        let report = ProviderUsage::from_report;
        assert!(report(10, Some(11), None, 4, None, 14).is_none());
        assert!(report(10, None, Some(11), 4, None, 14).is_none());
        assert!(report(10, Some(7), Some(4), 4, None, 14).is_none());
        assert!(report(10, None, None, 4, Some(5), 14).is_none());
        assert!(report(10, None, None, 4, None, 15).is_none());
        assert!(report(1 << 53, None, None, 0, None, 1 << 53).is_none());
        assert!(report(u64::MAX, None, None, 1, None, 0).is_none());
    }
}
