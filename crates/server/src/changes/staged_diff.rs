//! Private, staged-only orchestration over a trusted host reader. No route,
//! filesystem access, Git invocation, working-tree input, or prompt integration.
//!
//! A future host must independently authorize content (status is not a grant),
//! resolve the one selected row inside the pinned checkout, and provide a
//! confined reader whose observation and object identity checks cannot be
//! redirected by repository or renderer input. This module does not implement
//! that host or establish atomic release against external writers.
use super::local_file_diff::{compare, Comparison};

const MAX_BLOB: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Oid(pub(super) [u8; 20]);

/// A host-issued content grant, never a status scope or supplied by a renderer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Grant {
    pub(super) checkout: u64,
    pub(super) generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) oid: Oid,
    pub(super) mode: u32,
}

/// Only a normal, unique stage-0 entry qualifies. Intent-to-add, unmerged,
/// sparse/unsupported entries or unresolved metadata must not become Stage0.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum IndexEntry {
    Stage0(Entry),
    Unsupported,
}

/// Host-owned pin for one row, never reconstructed from a client's path/ref.
/// `index_revision` must identify the exact per-worktree index bytes, not
/// merely the selected blob. `view_epoch` must change for observed checkout,
/// HEAD attachment/branch, or admin/index file identity changes even if the
/// commit and index bytes are identical. `row` is a host-local selection key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) grant: Grant,
    pub(super) row: u64,
    pub(super) view_epoch: u64,
    pub(super) head: Oid,
    pub(super) index_revision: Oid,
    pub(super) committed: Option<Entry>,
    pub(super) indexed: IndexEntry,
}

pub(super) enum ObjectKind {
    Blob,
    Other,
}

pub(super) struct Metadata {
    pub(super) kind: ObjectKind,
    pub(super) size: u64,
}

/// Trusted internal boundary, not an arbitrary-repository reader. All calls
/// stay bound to the checkout granted by the host. `observe` must freshly
/// check the independent content grant plus all binding fields; `None` is
/// denial. Object methods must verify the requested identity, not resolve
/// a symbolic ref or follow repository redirects. Metadata returns no bytes.
/// `read_prefix` fills up to the buffer length, stopping early only at EOF,
/// and returns the actual count. The core provides one byte of headroom to
/// detect an inconsistent size without accepting partial output.
pub(super) trait Reader {
    fn observe(&mut self) -> Result<Option<Binding>, Rejection>;
    fn metadata(&mut self, oid: Oid) -> Result<Metadata, Rejection>;
    fn read_prefix(&mut self, oid: Oid, buffer: &mut [u8]) -> Result<usize, Rejection>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rejection {
    Denied,
    Stale,
    Unsupported,
    TooLarge,
    Unavailable,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) enum Preview {
    Unchanged,
    Edits(Vec<Edit>),
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) struct Edit {
    pub(super) before_line: usize,
    pub(super) after_line: usize,
    pub(super) removed: String,
    pub(super) added: String,
}

fn current(reader: &mut impl Reader, expected: Binding) -> Result<(), Rejection> {
    match reader.observe()? {
        Some(now) if now == expected => Ok(()),
        Some(now) if now.grant == expected.grant => Err(Rejection::Stale),
        _ => Err(Rejection::Denied),
    }
}

fn blob_size(data: Metadata) -> Result<usize, Rejection> {
    if !matches!(data.kind, ObjectKind::Blob) {
        return Err(Rejection::Unsupported);
    }
    if data.size > MAX_BLOB as u64 {
        return Err(Rejection::TooLarge);
    }
    Ok(data.size as usize)
}

fn read_blob(reader: &mut impl Reader, oid: Oid, size: usize) -> Result<Vec<u8>, Rejection> {
    let mut buffer = vec![0; size + 1];
    if reader.read_prefix(oid, &mut buffer)? != size {
        return Err(Rejection::Unavailable);
    }
    buffer.truncate(size);
    Ok(buffer)
}

/// The host asks for exactly HEAD → index; no worktree state enters this API.
pub(super) fn preview(expected: Binding, reader: &mut impl Reader) -> Result<Preview, Rejection> {
    current(reader, expected)?;
    let (Some(before), IndexEntry::Stage0(after)) = (expected.committed, expected.indexed) else {
        return Err(Rejection::Unsupported);
    };
    if before.mode != after.mode || !matches!(before.mode, 0o100644 | 0o100755) {
        return Err(Rejection::Unsupported);
    }

    // Preflight both objects before requesting either payload. Recheck the
    // live binding before exposing data-derived failures as well as success.
    let sizes = (|| -> Result<(usize, usize), Rejection> {
        let before_info = reader.metadata(before.oid)?;
        let after_info = reader.metadata(after.oid)?;
        Ok((blob_size(before_info)?, blob_size(after_info)?))
    })();
    current(reader, expected)?;
    let (before_size, after_size) = sizes?;
    let old = read_blob(reader, before.oid, before_size);
    current(reader, expected)?;
    let old = old?;
    let output = read_blob(reader, after.oid, after_size).and_then(|new| {
        match compare(&old, &new) {
            Comparison::Unchanged => Ok(Preview::Unchanged),
            Comparison::Edits(edits) => Ok(Preview::Edits(
                edits
                    .into_iter()
                    .map(|e| Edit {
                        before_line: e.before_line,
                        after_line: e.after_line,
                        removed: e.removed.to_owned(),
                        added: e.added.to_owned(),
                    })
                    .collect(),
            )),
            Comparison::Binary => Err(Rejection::Unsupported),
            Comparison::TooLarge => Err(Rejection::TooLarge),
        }
    });
    current(reader, expected)?;
    output
}
