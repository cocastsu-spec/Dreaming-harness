//! Offline retrieval protocol over caller-verified, complete admitted corpora.
//! A matching stamp alone does not attest to dirty-file bytes. No filesystem,
//! static-analysis, provider, permission, or prompt-send capability lives here.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

const MAX_PATHS: usize = 24;
const MAX_FILE: usize = 64 * 1024;
const MAX_CORPUS: usize = 128 * 1024;
const MAX_RESULTS: usize = 32;
const MAX_BUDGET: usize = 32 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct Stamp<'a> {
    pub(crate) workspace: &'a str,
    pub(crate) grant_epoch: u64,
    pub(crate) revision: u64,
}

/// Every currently present admitted source must appear exactly once. A caller
/// must not translate read failures into omissions. Paths alone grant nothing.
#[derive(Clone, Copy)]
pub(crate) struct Corpus<'a> {
    pub(crate) stamp: Stamp<'a>,
    pub(crate) allowed_paths: &'a [&'a str],
    pub(crate) sources: &'a [Source<'a>],
}

#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    pub(crate) path: &'a str,
    pub(crate) bytes: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    InvalidInput,
    Limit,
    StaleCorpus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    /// Exact case-sensitive UTF-8 substring on one line. Not a regex.
    Literal,
    /// Exact lexical identifier; if absent, try a literal substring.
    Name,
    /// Search only lexical import-like lines. Not a dependency graph.
    Imports,
}

pub(crate) struct Query<'a> {
    pub(crate) mode: Mode,
    pub(crate) needle: &'a str,
    pub(crate) within: Option<&'a str>,
    pub(crate) hit_limit: usize,
    pub(crate) byte_limit: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reason {
    ExactLiteral,
    ExactName,
    ImportHint,
    LiteralFallback,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Span<'a> {
    pub(crate) path: &'a str,
    pub(crate) line: usize,
    /// Zero-based, half-open byte offsets into the exact admitted source.
    /// The line terminator, if any, is included rather than normalized.
    pub(crate) bytes: Range<usize>,
    pub(crate) text: &'a str,
    pub(crate) reason: Reason,
}

pub(crate) struct Pack<'a> {
    pub(crate) stamp: Stamp<'a>,
    pub(crate) spans: Vec<Span<'a>>,
    pub(crate) omitted_for_budget: usize,
}

struct Checked<'a> {
    allowed: BTreeSet<&'a str>,
    bodies: BTreeMap<&'a str, &'a str>,
}

fn valid_label(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part.trim() == part)
}

fn check(input: Corpus<'_>) -> Result<Checked<'_>, Error> {
    let stamp = input.stamp;
    if stamp.workspace.is_empty()
        || stamp.workspace.len() > 256
        || !stamp
            .workspace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        || stamp.grant_epoch == 0
        || stamp.revision == 0
    {
        return Err(Error::InvalidInput);
    }
    if input.allowed_paths.len() > MAX_PATHS || input.sources.len() > MAX_PATHS {
        return Err(Error::Limit);
    }
    let mut allowed = BTreeSet::new();
    for &path in input.allowed_paths {
        if !valid_label(path) || !allowed.insert(path) {
            return Err(Error::InvalidInput);
        }
    }
    let mut bodies = BTreeMap::new();
    let mut total = 0;
    for source in input.sources {
        if !allowed.contains(source.path) || bodies.contains_key(source.path) {
            return Err(Error::InvalidInput);
        }
        if source.bytes.len() > MAX_FILE || total + source.bytes.len() > MAX_CORPUS {
            return Err(Error::Limit);
        }
        total += source.bytes.len();
        let body = std::str::from_utf8(source.bytes).map_err(|_| Error::InvalidInput)?;
        if body.contains('\0') {
            return Err(Error::InvalidInput);
        }
        bodies.insert(source.path, body);
    }
    Ok(Checked { allowed, bodies })
}

struct Shard {
    body: String,
    lines: Vec<Range<usize>>,
    names: BTreeMap<String, Vec<usize>>,
    imports: Vec<usize>,
}

fn word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn import_hint(line: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix("pub ").unwrap_or(line);
    ["use ", "import ", "from ", "extern crate ", "#include "]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

impl Shard {
    fn new(body: &str) -> Self {
        let mut shard = Self {
            body: body.to_owned(),
            lines: Vec::new(),
            names: BTreeMap::new(),
            imports: Vec::new(),
        };
        let mut start = 0;
        for (n, line) in body.split_inclusive('\n').enumerate() {
            let end = start + line.len();
            shard.lines.push(start..end);
            start = end;
            if import_hint(line) {
                shard.imports.push(n);
            }
            for name in line.split(|ch| !word(ch)).filter(|name| !name.is_empty()) {
                let rows = shard.names.entry(name.to_owned()).or_default();
                if rows.last() != Some(&n) {
                    rows.push(n);
                }
            }
        }
        shard
    }
}

pub(crate) struct Index {
    workspace: String,
    grant_epoch: u64,
    revision: u64,
    allowed: BTreeSet<String>,
    shards: BTreeMap<String, Arc<Shard>>,
}

impl Index {
    fn same_domain(&self, stamp: Stamp<'_>, checked: &Checked<'_>) -> bool {
        self.workspace == stamp.workspace
            && self.grant_epoch == stamp.grant_epoch
            && self
                .allowed
                .iter()
                .map(String::as_str)
                .eq(checked.allowed.iter().copied())
    }

    fn same_bytes(&self, checked: &Checked<'_>) -> bool {
        self.shards.len() == checked.bodies.len()
            && self.shards.iter().all(|(path, shard)| {
                checked
                    .bodies
                    .get(path.as_str())
                    .is_some_and(|body| shard.body == *body)
            })
    }

    /// Consume a host-admitted generation atomically. Prior shards are reusable
    /// only at exactly the same authority and logical path, with equal bytes.
    pub(crate) fn build(input: Corpus<'_>, prior: Option<&Self>) -> Result<Self, Error> {
        let next = check(input)?;
        let stamp = input.stamp;
        let reuse = match prior.filter(|old| old.workspace == stamp.workspace) {
            Some(old) if stamp.grant_epoch < old.grant_epoch => return Err(Error::StaleCorpus),
            Some(old) if stamp.grant_epoch == old.grant_epoch => {
                if !old.same_domain(stamp, &next)
                    || old.revision > stamp.revision
                    || (old.revision == stamp.revision && !old.same_bytes(&next))
                {
                    return Err(Error::StaleCorpus);
                }
                Some(old)
            }
            // A different workspace or a host-admitted new grant epoch starts
            // with entirely new shards, even when the bytes happen to match.
            _ => None,
        };
        let mut shards = BTreeMap::new();
        for (path, body) in next.bodies {
            let old = reuse
                .and_then(|old| old.shards.get(path))
                .filter(|shard| shard.body == body);
            let shard = old.cloned().unwrap_or_else(|| Arc::new(Shard::new(body)));
            shards.insert(path.to_owned(), shard);
        }
        Ok(Self {
            workspace: stamp.workspace.to_owned(),
            grant_epoch: stamp.grant_epoch,
            revision: stamp.revision,
            allowed: next.allowed.into_iter().map(str::to_owned).collect(),
            shards,
        })
    }

    /// Reject stale/changed bytes before ranking, even if they carry the same
    /// revision and even when the changed file cannot match the query.
    pub(crate) fn query(&self, live: Corpus<'_>, query: Query<'_>) -> Result<Pack<'_>, Error> {
        let checked = check(live)?;
        if self.revision != live.stamp.revision
            || !self.same_domain(live.stamp, &checked)
            || !self.same_bytes(&checked)
        {
            return Err(Error::StaleCorpus);
        }
        if query.needle.trim().is_empty()
            || query.needle.len() > 4096
            || query.needle.contains(['\n', '\r', '\0'])
            || query.within.is_some_and(|path| !valid_label(path))
            || (query.mode == Mode::Name && !query.needle.chars().all(word))
        {
            return Err(Error::InvalidInput);
        }
        let mut pack = Pack {
            stamp: Stamp {
                workspace: &self.workspace,
                grant_epoch: self.grant_epoch,
                revision: self.revision,
            },
            spans: Vec::new(),
            omitted_for_budget: 0,
        };
        let hit_limit = query.hit_limit.min(MAX_RESULTS);
        let mut remaining = query.byte_limit.min(MAX_BUDGET);
        let selected = || {
            self.shards
                .iter()
                .filter(|(path, _)| query.within.is_none_or(|wanted| wanted == path.as_str()))
        };
        let has_name = query.mode == Mode::Name
            && selected().any(|(_, shard)| shard.names.contains_key(query.needle));

        'files: for (path, shard) in selected() {
            let (reason, lines): (_, Box<dyn Iterator<Item = usize> + '_>) =
                match query.mode {
                    Mode::Literal => (
                        Reason::ExactLiteral,
                        Box::new((0..shard.lines.len()).filter(|&n| {
                            shard.body[shard.lines[n].clone()].contains(query.needle)
                        })),
                    ),
                    Mode::Imports => (
                        Reason::ImportHint,
                        Box::new(shard.imports.iter().copied().filter(|&n| {
                            shard.body[shard.lines[n].clone()].contains(query.needle)
                        })),
                    ),
                    Mode::Name if has_name => (
                        Reason::ExactName,
                        Box::new(shard.names.get(query.needle).into_iter().flatten().copied()),
                    ),
                    Mode::Name => (
                        Reason::LiteralFallback,
                        Box::new((0..shard.lines.len()).filter(|&n| {
                            shard.body[shard.lines[n].clone()].contains(query.needle)
                        })),
                    ),
                };
            for n in lines {
                if pack.spans.len() >= hit_limit {
                    break 'files;
                }
                let bytes = shard.lines[n].clone();
                let charge = path.len() + bytes.len();
                if charge > remaining {
                    pack.omitted_for_budget += 1;
                    continue;
                }
                remaining -= charge;
                pack.spans.push(Span {
                    path,
                    line: n + 1,
                    text: &shard.body[bytes.clone()],
                    bytes,
                    reason,
                });
            }
        }
        Ok(pack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corpus<'a>(
        revision: u64,
        allowed_paths: &'a [&'a str],
        sources: &'a [Source<'a>],
    ) -> Corpus<'a> {
        Corpus {
            stamp: Stamp {
                workspace: "workspace-a",
                grant_epoch: 1,
                revision,
            },
            allowed_paths,
            sources,
        }
    }

    fn source<'a>(path: &'a str, text: &'a str) -> Source<'a> {
        Source {
            path,
            bytes: text.as_bytes(),
        }
    }

    fn query(mode: Mode, needle: &str) -> Query<'_> {
        Query {
            mode,
            needle,
            within: None,
            hit_limit: 4,
            byte_limit: 256,
        }
    }

    #[test]
    fn build_refuses_same_epoch_grant_set_change() {
        let wide = ["a.rs", "b.rs"];
        let narrow = ["a.rs"];
        let files = [source("a.rs", "// current")];
        let current = Index::build(corpus(7, &wide, &files), None).unwrap();
        assert!(matches!(
            Index::build(corpus(8, &narrow, &files), Some(&current)),
            Err(Error::StaleCorpus)
        ));
        let current = Index::build(corpus(7, &narrow, &files), None).unwrap();
        assert!(matches!(
            Index::build(corpus(8, &wide, &files), Some(&current)),
            Err(Error::StaleCorpus)
        ));
    }

    #[test]
    fn build_refuses_older_grant_epoch_even_with_newer_revision() {
        let paths = ["a.rs"];
        let files = [source("a.rs", "// current")];
        let epoch_one = corpus(9, &paths, &files);
        let epoch_two = Corpus {
            stamp: Stamp {
                grant_epoch: 2,
                revision: 2,
                ..epoch_one.stamp
            },
            ..epoch_one
        };
        let old = Index::build(epoch_one, None).unwrap();
        let current = Index::build(epoch_two, Some(&old)).unwrap();
        assert!(!Arc::ptr_eq(&old.shards["a.rs"], &current.shards["a.rs"]));
        assert!(matches!(
            Index::build(epoch_one, Some(&current)),
            Err(Error::StaleCorpus)
        ));
    }

    #[test]
    fn build_refuses_older_revision_but_does_not_share_across_workspaces() {
        let paths = ["a.rs"];
        let files = [source("a.rs", "// current")];
        let current = corpus(7, &paths, &files);
        let old = Index::build(current, None).unwrap();
        let older = corpus(6, &paths, &files);
        assert!(matches!(
            Index::build(older, Some(&old)),
            Err(Error::StaleCorpus)
        ));
        let elsewhere = Corpus {
            stamp: Stamp {
                workspace: "workspace-b",
                ..older.stamp
            },
            ..older
        };
        let next = Index::build(elsewhere, Some(&old)).unwrap();
        assert!(!Arc::ptr_eq(&old.shards["a.rs"], &next.shards["a.rs"]));
    }

    #[test]
    fn dirty_bytes_with_same_stamp_are_not_a_current_witness() {
        let allowed = ["src/lib.rs", "src/unrelated.rs"];
        let old = [
            source(allowed[0], "fn anchor() {}"),
            source(allowed[1], "// 10\r\n"),
        ];
        let dirty = [
            source(allowed[0], "fn anchor() {}"),
            source(allowed[1], "// 11\r\n"),
        ];
        let a = corpus(7, &allowed, &old);
        let b = corpus(7, &allowed, &dirty);
        let index = Index::build(a, None).unwrap();
        assert_eq!(
            index
                .query(a, query(Mode::Name, "anchor"))
                .unwrap()
                .spans
                .len(),
            1
        );
        assert!(matches!(
            index.query(b, query(Mode::Name, "anchor")),
            Err(Error::StaleCorpus)
        ));
        assert!(matches!(
            Index::build(b, Some(&index)),
            Err(Error::StaleCorpus)
        ));
        let missing = corpus(7, &allowed, &old[..1]);
        assert!(matches!(
            index.query(missing, query(Mode::Name, "anchor")),
            Err(Error::StaleCorpus)
        ));
    }

    #[test]
    fn rename_is_delete_add_even_with_duplicate_contents() {
        let allowed = ["a.rs", "b.rs", "z.rs", "l.rs"];
        let old = [
            source("a.rs", "fn twice() {}"),
            source("b.rs", "fn twice() {}"),
            source("l.rs", "fn kept() {}"),
        ];
        let new = [
            source("z.rs", "fn twice() {}"),
            source("l.rs", "fn kept() {}"),
        ];
        let a = corpus(1, &allowed, &old);
        let b = corpus(2, &allowed, &new);
        let prior = Index::build(a, None).unwrap();
        let incremental = Index::build(b, Some(&prior)).unwrap();
        let clean = Index::build(b, None).unwrap();
        assert!(Arc::ptr_eq(
            &incremental.shards["l.rs"],
            &prior.shards["l.rs"]
        ));
        for old_path in ["a.rs", "b.rs"] {
            assert!(!Arc::ptr_eq(
                &incremental.shards["z.rs"],
                &prior.shards[old_path]
            ));
        }
        let hits = incremental
            .query(b, query(Mode::Name, "twice"))
            .unwrap()
            .spans;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "z.rs");
        assert_eq!(
            hits,
            clean.query(b, query(Mode::Name, "twice")).unwrap().spans
        );
        assert!(matches!(
            prior.query(b, query(Mode::Name, "twice")),
            Err(Error::StaleCorpus)
        ));
        let denied = corpus(2, &["a.rs", "l.rs"], &new);
        assert!(matches!(
            Index::build(denied, Some(&prior)),
            Err(Error::InvalidInput)
        ));
        let revoked = Corpus {
            stamp: Stamp {
                grant_epoch: 2,
                ..b.stamp
            },
            ..b
        };
        assert!(matches!(
            incremental.query(revoked, query(Mode::Name, "twice")),
            Err(Error::StaleCorpus)
        ));
    }

    #[test]
    fn exact_literal_and_import_modes_do_not_compete_with_generic_symbols() {
        let allowed = ["a.rs", "m.rs", "z.rs"];
        let files = [
            source("a.rs", "// foo\npub fn decode_frame() {}\n"),
            source("m.rs", "use crate::a::decode_frame;\r\n"),
            source("z.rs", "fn shell() { partialfoo::bar_đọc(); }"),
        ];
        let live = corpus(2, &allowed, &files);
        let index = Index::build(live, None).unwrap();
        let hits = index
            .query(live, query(Mode::Literal, "foo::bar"))
            .unwrap()
            .spans;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "z.rs");
        let imports = index
            .query(live, query(Mode::Imports, "decode_frame"))
            .unwrap()
            .spans;
        assert_eq!(imports.len(), 1);
        let span = &imports[0];
        assert_eq!(
            (span.path, span.line, span.reason),
            ("m.rs", 1, Reason::ImportHint)
        );
        assert_eq!(span.text.as_bytes(), &files[1].bytes[span.bytes.clone()]);
        assert!(span.text.ends_with("\r\n"));
        let fallback = index
            .query(live, query(Mode::Name, "code_fra"))
            .unwrap()
            .spans;
        assert_eq!(fallback[0].reason, Reason::LiteralFallback);
        let path_filter = Query {
            within: Some("z.rs"),
            ..query(Mode::Name, "decode_frame")
        };
        assert!(index.query(live, path_filter).unwrap().spans.is_empty());
    }

    #[test]
    fn budget_does_not_consume_result_slots_or_split_text() {
        let allowed = ["a.rs", "z.rs"];
        let long = format!("fn anchor() {{ /* {} */ }}", "đọc".repeat(500));
        let files = [
            source("a.rs", &long),
            source("z.rs", "// anchor: tiếng Việt"),
        ];
        let live = corpus(2, &allowed, &files);
        let index = Index::build(live, None).unwrap();
        let limited = Query {
            hit_limit: 1,
            byte_limit: 50,
            ..query(Mode::Name, "anchor")
        };
        let pack = index.query(live, limited).unwrap();
        assert_eq!(pack.omitted_for_budget, 1);
        assert_eq!(pack.spans[0].path, "z.rs");
        assert_eq!(pack.spans[0].text, "// anchor: tiếng Việt");
        assert_eq!(pack.stamp.revision, 2);
    }

    #[test]
    fn invalid_sources_and_implicit_renaming_are_refused() {
        let path = "src/a.rs";
        let files = [Source {
            path,
            bytes: b"\xff",
        }];
        let allowed = [path];
        assert!(matches!(
            Index::build(corpus(1, &allowed, &files), None),
            Err(Error::InvalidInput)
        ));
        let files = [source(path, "// a"), source(path, "// b")];
        assert!(matches!(
            Index::build(corpus(1, &allowed, &files), None),
            Err(Error::InvalidInput)
        ));
        let files = [source("../outside", "probe")];
        assert!(matches!(
            Index::build(corpus(1, &["../outside"], &files), None),
            Err(Error::InvalidInput)
        ));
    }
}
