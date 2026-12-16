//! An offline context-pack candidate. Nothing in this module grants filesystem access.
//! A future host adapter must supply a verified snapshot and check the grant atomically
//! at handoff; this module is deliberately not wired to routes, tools, or providers.
mod evidence;
mod handoff;
mod index;
mod memory;
#[cfg(test)]
mod oracle;
mod scope;

use index::{Index, Kind};
use scope::Scope;

const PACK_VERSION: u16 = 1;
const MAX_PACK_BYTES: usize = 32 * 1024;

struct Snapshot {
    grant: Scope,
    revision: u64,
    index: Index,
}

/// Mutable assembly for one caller-verified revision. Only a frozen snapshot
/// can produce packs; beginning another build requires another builder.
struct SnapshotBuilder {
    grant: Scope,
    revision: u64,
    index: Index,
}

pub(crate) struct Entry {
    pub(crate) path: String,
    pub(crate) first_line: usize,
    pub(crate) last_line: usize,
    reason: Kind,
    pub(crate) body: String,
}

impl Entry {
    pub(crate) fn reason_label(&self) -> &'static str {
        match self.reason {
            Kind::Symbol => "symbol",
            Kind::Dependency => "dependency",
            Kind::Text => "text",
            Kind::Literal => "literal",
        }
    }
}

pub(crate) struct Pack {
    pub(crate) version: u16,
    pub(crate) revision: u64,
    pub(crate) entries: Vec<Entry>,
    pub(crate) omitted_for_budget: usize,
}

/// Input from a local preview fixture, not credentials or live host state.
pub(crate) struct PreviewScope<'a> {
    pub(crate) workspace: &'a str,
    pub(crate) epoch: u64,
    pub(crate) paths: &'a [&'a str],
    pub(crate) revision: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PreviewError {
    InvalidScope,
    StaleScope,
    InvalidSource,
    Refused,
    Unmeasured,
}

/// Offline example entry point: no I/O, provider use, or authority transfer.
/// Ensure scope matches before indexing fixture bytes. Never partially return
/// a pack when a distinct path or its admitted content is rejected.
pub(crate) fn offline_preview(
    expected: PreviewScope<'_>,
    live: PreviewScope<'_>,
    inputs: &[(&str, &str)],
    query: &str,
    hit_limit: usize,
    byte_limit: usize,
) -> Result<(Pack, u64), PreviewError> {
    let expected_grant = Scope::new(expected.workspace, expected.epoch, expected.paths)
        .ok_or(PreviewError::InvalidScope)?;
    let live_grant =
        Scope::new(live.workspace, live.epoch, live.paths).ok_or(PreviewError::InvalidScope)?;
    if expected.revision != live.revision || !expected_grant.same_grant(&live_grant) {
        return Err(PreviewError::StaleScope);
    }
    let mut builder = SnapshotBuilder::new(expected_grant, expected.revision);
    let mut paths = std::collections::BTreeSet::new();
    for &(path, body) in inputs {
        if !paths.insert(path) || !builder.upsert(path, body) {
            return Err(PreviewError::InvalidSource);
        }
    }
    let snapshot = builder.freeze();
    let start = std::time::Instant::now();
    let pack = snapshot
        .pack(&live_grant, live.revision, query, hit_limit, byte_limit)
        .ok_or(PreviewError::Refused)?;
    let end = std::time::Instant::now();
    let local =
        evidence::LocalRetrieval::for_pack(start, end, evidence::LocalCache::Bypassed, &pack)
            .ok_or(PreviewError::Unmeasured)?;
    let elapsed_ns =
        u64::try_from(local.elapsed.as_nanos()).map_err(|_| PreviewError::Unmeasured)?;
    Ok((pack, elapsed_ns))
}

impl SnapshotBuilder {
    fn new(grant: Scope, revision: u64) -> Self {
        Self {
            grant,
            revision,
            index: Index::default(),
        }
    }

    // The caller must get bytes from the verified revision, not from a path supplied
    // by a model. This boundary performs no filesystem I/O.
    fn upsert(&mut self, path: &str, text: &str) -> bool {
        let grant = &self.grant;
        grant.allows(grant.workspace(), grant.grant_epoch(), path) && self.index.upsert(path, text)
    }

    fn remove(&mut self, path: &str) -> bool {
        self.index.remove(path)
    }

    /// Move the completed index without copying it. Revision identity across
    /// independent builds still belongs to the caller.
    fn freeze(self) -> Snapshot {
        Snapshot {
            grant: self.grant,
            revision: self.revision,
            index: self.index,
        }
    }
}

impl Snapshot {
    fn pack(
        &self,
        live_grant: &Scope,
        revision: u64,
        query: &str,
        hit_limit: usize,
        byte_limit: usize,
    ) -> Option<Pack> {
        if self.revision != revision || !self.grant.same_grant(live_grant) {
            return None;
        }
        let mut remaining = byte_limit.min(MAX_PACK_BYTES);
        let mut pack = Pack {
            version: PACK_VERSION,
            revision,
            entries: Vec::new(),
            omitted_for_budget: 0,
        };
        for hit in self.index.query(query, hit_limit) {
            if !live_grant.allows(live_grant.workspace(), live_grant.grant_epoch(), &hit.path) {
                return None;
            }
            let (first_line, last_line) = (hit.line, hit.end_line);
            let span = last_line.checked_sub(first_line)?.checked_add(1)?;
            let start = first_line.checked_sub(1)?;
            let body = self
                .index
                .body(&hit.path)?
                .lines()
                .skip(start)
                .take(span)
                .collect::<Vec<_>>();
            if body.len() != span {
                return None;
            }
            let body = body.join("\n");
            // Charge all path/body UTF-8 bytes. This is not a tokenizer/provider metric.
            let charge = hit.path.len().checked_add(body.len())?;
            if charge > remaining {
                pack.omitted_for_budget += 1;
                continue;
            }
            remaining -= charge;
            pack.entries.push(Entry {
                path: hit.path,
                first_line,
                last_line,
                reason: hit.kind,
                body,
            });
        }
        Some(pack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_only_admitted_paths_and_refuses_stale_revision_or_grant() {
        let grant = Scope::new("workspace-a", 1, &["src/visible.rs"]).unwrap();
        let mut builder = SnapshotBuilder::new(grant.clone(), 42);
        assert!(builder.upsert("src/visible.rs", "fn anchor() {}"));
        assert!(!builder.upsert("src/secret.rs", "fn anchor() {}"));
        let snapshot = builder.freeze();
        let pack = snapshot.pack(&grant, 42, "anchor", 8, 100).unwrap();
        assert_eq!((pack.version, pack.revision), (1, 42));
        assert_eq!(pack.entries.len(), 1);
        assert_eq!(pack.entries[0].path, "src/visible.rs");
        assert_eq!(
            (pack.entries[0].first_line, pack.entries[0].last_line),
            (1, 1)
        );
        assert_eq!(pack.entries[0].body, "fn anchor() {}");
        assert!(snapshot.pack(&grant, 43, "anchor", 8, 100).is_none());
        let revocation = Scope::new("workspace-a", 2, &[]).unwrap();
        assert!(snapshot.pack(&revocation, 42, "anchor", 8, 100).is_none());
        let narrowed = Scope::new("workspace-a", 1, &[]).unwrap();
        assert!(snapshot.pack(&narrowed, 42, "anchor", 8, 100).is_none());
    }

    #[test]
    fn rename_removes_old_body_and_budget_never_splits_utf8() {
        let grant = Scope::new("workspace-a", 1, &["src/old.rs", "src/new.rs"]).unwrap();
        let mut builder = SnapshotBuilder::new(grant.clone(), 1);
        assert!(builder.upsert("src/old.rs", "fn anchor() { /* tiếng Việt */ }"));
        assert!(builder.remove("src/old.rs"));
        assert!(builder.upsert("src/new.rs", "fn anchor() { /* tiếng Việt */ }"));
        let snapshot = builder.freeze();
        let small = snapshot.pack(&grant, 1, "anchor", 8, 4).unwrap();
        assert!(small.entries.is_empty());
        assert_eq!(small.omitted_for_budget, 1);
        let full = snapshot.pack(&grant, 1, "anchor", 8, 128).unwrap();
        assert_eq!(full.entries.len(), 1);
        assert_eq!(full.entries[0].path, "src/new.rs");
        assert!(full.entries[0].body.contains("tiếng Việt"));
    }

    #[test]
    fn new_revision_does_not_change_an_earlier_frozen_snapshot() {
        let grant = Scope::new("workspace-a", 1, &["src/lib.rs"]).unwrap();
        let frozen = |revision, body| {
            let mut builder = SnapshotBuilder::new(grant.clone(), revision);
            assert!(builder.upsert("src/lib.rs", body));
            builder.freeze()
        };
        let old = frozen(42, "fn anchor() { /* old */ }");
        let new = frozen(43, "fn anchor() { /* new */ }");
        assert!(old.pack(&grant, 43, "anchor", 1, 128).is_none());
        assert!(new.pack(&grant, 42, "anchor", 1, 128).is_none());
        let old_pack = old.pack(&grant, 42, "anchor", 1, 128).unwrap();
        let new_pack = new.pack(&grant, 43, "anchor", 1, 128).unwrap();
        assert!(old_pack.entries[0].body.ends_with("/* old */ }"));
        assert!(new_pack.entries[0].body.ends_with("/* new */ }"));
    }

    #[test]
    fn preview_rejects_mismatched_grants_before_handling_source_rows() {
        let scope = |epoch| PreviewScope {
            workspace: "workspace-a",
            epoch,
            paths: &["src/lib.rs"],
            revision: 42,
        };
        let valid = [("src/lib.rs", "fn anchor() {}")];
        let outside = [("src/outside.rs", "fn anchor() {}")];
        let (result, _) = offline_preview(scope(1), scope(1), &valid, "anchor", 8, 128).unwrap();
        assert_eq!(result.entries[0].reason_label(), "symbol");
        assert_eq!(
            offline_preview(scope(1), scope(2), &outside, "anchor", 8, 128).err(),
            Some(PreviewError::StaleScope),
        );
        assert_eq!(
            offline_preview(scope(1), scope(1), &outside, "anchor", 8, 128).err(),
            Some(PreviewError::InvalidSource),
        );
        assert_eq!(
            offline_preview(scope(1), scope(1), &[valid[0], valid[0]], "anchor", 8, 128).err(),
            Some(PreviewError::InvalidSource),
        );
    }
}
