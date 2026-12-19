//! Staged-only adapter over a trusted, bounded decoder and a host-frozen pair.
//! No filesystem, path, Git subprocess, decoder, or production exposure here.
//!
//! A future host must establish the exact authorized checkout and row, pin the
//! objects, and prove the storage conditions below. The pair's bytes must come
//! from that frozen source; flags are evidence from the trusted host, not a
//! scanner or client input. A future decoder must enforce limits while
//! decoding, including its own deadline; postchecks alone cannot stop a stuck
//! decoder or undo excessive work. No fallback to ordinary Git acquisition.
use super::staged_diff::{Binding, IndexEntry, Metadata, ObjectKind, Oid, Reader, Rejection};
use std::time::{Duration, Instant};

const MAX_HEADER: usize = 64;
const HEADER_INPUT: usize = 4096;
const MAX_BLOB: usize = 64 * 1024;
const MAX_COMPRESSED: usize = 128 * 1024;
const MAX_WINDOW: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Topology {
    pub(super) both_primary_loose: bool,
    pub(super) alternates: bool,
    pub(super) replacements: bool,
    pub(super) lazy_or_promisor: bool,
    pub(super) unsupported: bool,
}

pub(super) struct FrozenObject<'a> {
    pub(super) oid: Oid,
    pub(super) compressed: &'a [u8],
}

/// Caller supplies only host-frozen bytes. One object is one complete loose
/// stream. No operation may resolve ref names, read from disk, or fetch bytes.
pub(super) struct FrozenPair<'a> {
    pub(super) binding: Binding,
    pub(super) topology: Topology,
    pub(super) objects: [FrozenObject<'a>; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) deadline: Instant,
    pub(super) compressed: usize,
    pub(super) header: usize,
    pub(super) body: usize,
}

/// Count bytes pulled into decoding, not only bytes consumed by zlib. The
/// compressed count can be positive when the decoded body count is zero.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Counts {
    pub(super) compressed: usize,
    pub(super) header: usize,
    pub(super) body: usize,
}

pub(super) struct Decoded {
    pub(super) header: Vec<u8>,
    pub(super) counts: Counts,
}

/// A trusted implementation must enforce each limit during the operation.
/// Header-only decoding ends at NUL and never materializes decoded body bytes.
/// Body decoding fills the supplied buffer without truncating silently. Its
/// limit includes one private overflow probe byte, never copied into the output.
/// Success requires validating exact object identity and one complete stream
/// (including checksum, EOF, and no trailing bytes). No partial result on error.
pub(super) trait Decoder {
    fn header(&mut self, bytes: &[u8], limits: Limits) -> Result<Decoded, Rejection>;
    fn body(
        &mut self, object: &FrozenObject<'_>, limits: Limits, out: &mut [u8],
    ) -> Result<Decoded, Rejection>;
}

struct Header {
    wire: Vec<u8>,
    size: usize,
}

pub(super) struct LooseReader<'a, D, F> {
    pair: FrozenPair<'a>,
    decoder: D,
    observe: F,
    deadline: Instant,
    headers: [Option<Header>; 2],
    next_body: usize,
}

fn live(deadline: Instant) -> Result<(), Rejection> {
    if Instant::now() >= deadline {
        Err(Rejection::Unavailable)
    } else {
        Ok(())
    }
}

fn parse(wire: &[u8]) -> Result<usize, Rejection> {
    let number = wire.strip_prefix(b"blob ").and_then(|w| w.strip_suffix(b"\0"))
        .ok_or(Rejection::Unsupported)?;
    if number.is_empty() || (number.len() > 1 && number[0] == b'0')
        || !number.iter().all(u8::is_ascii_digit) {
        return Err(Rejection::Unsupported);
    }
    let size = std::str::from_utf8(number).ok().and_then(|s| s.parse::<usize>().ok())
        .ok_or(Rejection::TooLarge)?;
    if size > MAX_BLOB { Err(Rejection::TooLarge) } else { Ok(size) }
}

fn counts(decoded: &Decoded, cap: Limits) -> Result<(), Rejection> {
    live(cap.deadline)?;
    let counts = decoded.counts;
    if counts.compressed == 0 || counts.compressed > cap.compressed
        || counts.header > cap.header || counts.header != decoded.header.len()
        || counts.body > cap.body {
        return Err(Rejection::Unavailable);
    }
    Ok(())
}

impl<'a, D, F> LooseReader<'a, D, F>
where
    D: Decoder,
    F: FnMut() -> Result<Option<Binding>, Rejection>,
{
    /// Even the bytes already frozen by the caller must fit the input cap.
    /// Deadline is a host-provided shared budget for the whole staged operation.
    pub(super) fn new(
        pair: FrozenPair<'a>, decoder: D, observe: F, deadline: Instant,
    ) -> Result<Self, Rejection> {
        live(deadline)?;
        let deadline = deadline.min(Instant::now() + MAX_WINDOW);
        let t = &pair.topology;
        if !t.both_primary_loose || t.alternates || t.replacements
            || t.lazy_or_promisor || t.unsupported {
            return Err(Rejection::Unsupported);
        }
        let (Some(committed), IndexEntry::Stage0(staged)) =
            (pair.binding.committed, pair.binding.indexed)
        else { return Err(Rejection::Unsupported); };
        if pair.objects[0].oid != committed.oid || pair.objects[1].oid != staged.oid
            || pair.objects.iter().any(|p| p.compressed.is_empty()) {
            return Err(Rejection::Unavailable);
        }
        if pair.objects.iter().any(|p| p.compressed.len() > MAX_COMPRESSED) {
            return Err(Rejection::TooLarge);
        }
        Ok(Self { pair, decoder, observe, deadline, headers: [None, None], next_body: 0 })
    }
}

impl<D, F> Reader for LooseReader<'_, D, F>
where
    D: Decoder,
    F: FnMut() -> Result<Option<Binding>, Rejection>,
{
    fn observe(&mut self) -> Result<Option<Binding>, Rejection> {
        live(self.deadline)?;
        let now = (self.observe)()?;
        live(self.deadline)?;
        match now {
            Some(b) if b.grant != self.pair.binding.grant => Err(Rejection::Denied),
            Some(b) if b != self.pair.binding => Err(Rejection::Stale),
            _ => Ok(now),
        }
    }

    fn metadata(&mut self, oid: Oid) -> Result<Metadata, Rejection> {
        live(self.deadline)?;
        let i = self.headers.iter().position(Option::is_none).ok_or(Rejection::Unavailable)?;
        let obj = &self.pair.objects[i];
        if obj.oid != oid { return Err(Rejection::Unavailable); }
        let cap = Limits {
            deadline: self.deadline,
            compressed: obj.compressed.len().min(HEADER_INPUT),
            header: MAX_HEADER, body: 0,
        };
        let decoded = self.decoder.header(&obj.compressed[..cap.compressed], cap)?;
        counts(&decoded, cap)?;
        let size = parse(&decoded.header)?;
        self.headers[i] = Some(Header { wire: decoded.header, size });
        Ok(Metadata { kind: ObjectKind::Blob, size: size as u64 })
    }

    fn read_prefix(&mut self, oid: Oid, out: &mut [u8]) -> Result<usize, Rejection> {
        live(self.deadline)?;
        if self.headers.iter().any(Option::is_none) { return Err(Rejection::Unavailable); }
        let i = self.next_body;
        let obj = self.pair.objects.get(i).ok_or(Rejection::Unavailable)?;
        let header = self.headers[i].as_ref().ok_or(Rejection::Unavailable)?;
        if obj.oid != oid || out.len() != header.size + 1 { return Err(Rejection::Unavailable); }
        self.next_body += 1;
        let cap = Limits {
            deadline: self.deadline, compressed: obj.compressed.len(),
            header: MAX_HEADER, body: header.size + 1,
        };
        let decoded = self.decoder.body(obj, cap, &mut out[..header.size])?;
        counts(&decoded, cap)?;
        if decoded.header != header.wire || decoded.counts.body != header.size
            || decoded.counts.compressed != obj.compressed.len() {
            return Err(Rejection::Unavailable);
        }
        Ok(decoded.counts.body)
    }
}
