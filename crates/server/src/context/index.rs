//! Ephemeral, per-file postings over already admitted UTF-8. Declaration and
//! import hints are lexical, not name resolution or proof of a dependency.
//! No paths are opened and no import or rename expands the caller's scope.
use super::scope::valid_path;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

const MAX_FILES: usize = 24;
const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_TOTAL_BYTES: usize = 128 * 1024;
const MAX_HITS: usize = 32;
const MAX_QUERY_TERMS: usize = 16;

// Declaration order is the first ranking key.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Kind {
    Symbol,
    Dependency,
    Text,
    Literal,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Hit {
    pub(super) path: String,
    // One-based inclusive lines, using the same str::lines as the packer.
    pub(super) line: usize,
    pub(super) end_line: usize,
    pub(super) kind: Kind,
}

struct Shard {
    body: String,
    postings: BTreeMap<String, Vec<(usize, Kind)>>,
}

#[derive(Default)]
pub(super) struct Index {
    files: BTreeMap<String, Shard>,
}

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c != '_' && !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

// Raw Rust identifiers have a lexical marker, not a declaration name.
// Keep the existing word tokenizer for postings and queries. Only promote a
// recognizably spelled name in a Rust declaration; this is not a Rust parser.
fn declaration_name(token: &str, rust: bool) -> Option<&str> {
    if rust {
        if let Some(raw) = token.strip_prefix("r#") {
            let first = raw.chars().next()?;
            if first != '_' && !first.is_alphabetic() {
                return None;
            }
            let name = words(raw).next()?;
            if matches!(name, "_" | "crate" | "self" | "Self" | "super") {
                return None;
            }
            // Do not promote a partial raw word when our lexical tokenizer
            // cannot represent the complete spelling (e.g. a combining mark).
            // Common declaration punctuation may immediately follow a name.
            let tail = raw.strip_prefix(name)?;
            if !tail
                .chars()
                .next()
                .is_none_or(|c| matches!(c, '(' | '<' | '{' | ':' | '=' | ';'))
            {
                return None;
            }
            return Some(name);
        }
    }
    words(token).next()
}

// Only classify a leading declaration, never an arbitrary occurrence of "fn".
fn hints(line: &str, rust: bool) -> (Option<&str>, bool) {
    let mut parts = line.split_whitespace().skip_while(|part| {
        matches!(
            *part,
            "pub" | "pub(crate)" | "pub(super)" | "async" | "unsafe" | "export"
        )
    });
    let keyword = parts.next().unwrap_or_default();
    let dependency = matches!(keyword, "use" | "import" | "from" | "#include")
        || (keyword == "extern" && parts.next() == Some("crate"))
        || (keyword == "mod"
            && line
                .split_once(';')
                .is_some_and(|(head, _)| !head.contains('{')));
    if dependency {
        return (None, true);
    }
    if matches!(
        keyword,
        "fn" | "struct"
            | "enum"
            | "trait"
            | "type"
            | "mod"
            | "const"
            | "static"
            | "macro_rules!"
            | "def"
            | "class"
            | "func"
            | "function"
            | "interface"
    ) {
        let name = parts.find(|p| !matches!(*p, "fn" | "mut"));
        // This index also recognizes foreign-language declaration keywords
        // in code-shaped text. Preserve their old heuristic even in .rs;
        // the raw identifier enhancement belongs only to Rust keywords.
        let raw_rust = rust && matches!(
            keyword,
            "fn" | "struct" | "enum" | "trait" | "type" | "mod" | "const" | "static" | "macro_rules!"
        );
        return (name.and_then(|s| declaration_name(s, raw_rust)), false);
    }
    (None, false)
}

impl Shard {
    fn new(path: &str, text: &str) -> Self {
        let rust = path.ends_with(".rs");
        let code = matches!(
            path.rsplit('.').next(),
            Some("rs" | "py" | "js" | "ts" | "jsx" | "tsx" | "go" | "c" | "cpp" | "h")
        );
        let mut postings: BTreeMap<String, Vec<(usize, Kind)>> = BTreeMap::new();
        for (n, line) in text.lines().enumerate() {
            let (name, dependency) = if code { hints(line, rust) } else { (None, false) };
            for term in words(line) {
                let rows = postings.entry(term.to_owned()).or_default();
                if rows.last().is_some_and(|&(last, _)| last == n + 1) {
                    continue;
                }
                let kind = if name == Some(term) {
                    Kind::Symbol
                } else if dependency {
                    Kind::Dependency
                } else {
                    Kind::Text
                };
                rows.push((n + 1, kind));
            }
        }
        Self {
            body: text.to_owned(),
            postings,
        }
    }
}

impl Index {
    pub(super) fn body(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(|file| file.body.as_str())
    }

    pub(super) fn remove(&mut self, path: &str) -> bool {
        self.files.remove(path).is_some()
    }

    // A rename is removal followed by independently admitted insertion. A
    // rejected replacement must not leave the previous body searchable.
    pub(super) fn upsert(&mut self, path: &str, text: &str) -> bool {
        self.remove(path);
        if !valid_path(path)
            || self.files.len() >= MAX_FILES
            || text.len() > MAX_FILE_BYTES
            || text.contains('\0')
            || self.files.values().map(|f| f.body.len()).sum::<usize>() + text.len()
                > MAX_TOTAL_BYTES
        {
            return false;
        }
        self.files.insert(path.to_owned(), Shard::new(path, text));
        true
    }

    // Case-sensitive OR. Rank by strongest kind, distinct query terms covered,
    // then stable path and line. Repeated words cannot stuff the ranking.
    pub(super) fn query(&self, query: &str, limit: usize) -> Vec<Hit> {
        let limit = limit.min(MAX_HITS);
        if limit == 0 || query.len() > 4096 || query.trim().is_empty() {
            return Vec::new();
        }
        let query = query.trim();
        let mut terms = BTreeSet::new();
        for term in words(query) {
            terms.insert(term);
            if terms.len() == MAX_QUERY_TERMS {
                break;
            }
        }
        let mut best = BTreeSet::new();
        for (path, file) in &self.files {
            // Shard::new emits each term's postings in ascending line order,
            // at most once per line. Merge borrowed cursors rather than build
            // a temporary map of every matching line. The same query bound
            // sizes the cursor array: no additional term is discarded here.
            let mut cursors: [&[(usize, Kind)]; MAX_QUERY_TERMS] = [&[]; MAX_QUERY_TERMS];
            let mut used = 0;
            for &term in &terms {
                if let Some(rows) = file.postings.get(term) {
                    cursors[used] = rows.as_slice();
                    used += 1;
                }
            }
            let cursors = &mut cursors[..used];
            while let Some(line) = cursors
                .iter()
                .filter_map(|rows| rows.first().map(|&(line, _)| line))
                .min()
            {
                let mut kind = Kind::Literal;
                let mut count = 0u8;
                for rows in cursors.iter_mut() {
                    if let Some((&(next, observed), tail)) = (*rows).split_first() {
                        if next == line {
                            kind = kind.min(observed);
                            count += 1;
                            *rows = tail;
                        }
                    }
                }
                best.insert((kind, Reverse(count), path, line));
                if best.len() > limit {
                    best.pop_last();
                }
            }
        }
        // Literal-only queries (e.g. "=>") and partial identifiers can still
        // match. Never interpret a pattern, open a file, or broaden the scope.
        if best.is_empty() {
            'files: for (path, file) in &self.files {
                for (n, line) in file.body.lines().enumerate() {
                    if line.contains(query) {
                        best.insert((Kind::Literal, Reverse(0), path, n + 1));
                        if best.len() == limit {
                            break 'files;
                        }
                    }
                }
            }
        }
        best.into_iter()
            .map(|(kind, _, path, line)| Hit {
                path: path.clone(),
                line,
                end_line: line,
                kind,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The prior all-line map ranker is a test oracle, not the production
    // implementation. Retain its original 16-term limit and ranking order.
    fn map_reference(index: &Index, query: &str, limit: usize) -> Vec<Hit> {
        let limit = limit.min(MAX_HITS);
        if limit == 0 || query.len() > 4096 || query.trim().is_empty() {
            return Vec::new();
        }
        let query = query.trim();
        let mut terms = BTreeSet::new();
        for term in words(query) {
            terms.insert(term);
            if terms.len() == 16 {
                break;
            }
        }
        let mut best = BTreeSet::new();
        for (path, file) in &index.files {
            let mut lines = BTreeMap::new();
            for &term in &terms {
                if let Some(rows) = file.postings.get(term) {
                    for &(line, kind) in rows {
                        let row = lines.entry(line).or_insert((kind, 0u8));
                        row.0 = row.0.min(kind);
                        row.1 += 1;
                    }
                }
            }
            for (line, (kind, count)) in lines {
                best.insert((kind, Reverse(count), path, line));
                if best.len() > limit {
                    best.pop_last();
                }
            }
        }
        // Literal-only queries (e.g. "=>") and partial identifiers can still
        // match. Never interpret a pattern, open a file, or broaden the scope.
        if best.is_empty() {
            'files: for (path, file) in &index.files {
                for (n, line) in file.body.lines().enumerate() {
                    if line.contains(query) {
                        best.insert((Kind::Literal, Reverse(0), path, n + 1));
                        if best.len() == limit {
                            break 'files;
                        }
                    }
                }
            }
        }
        best.into_iter()
            .map(|(kind, _, path, line)| Hit {
                path: path.clone(),
                line,
                end_line: line,
                kind,
            })
            .collect()
    }

    #[test]
    fn borrowed_posting_merge_matches_map_ranker_on_dense_and_mixed_inputs() {
        let mut index = Index::default();
        assert!(index.upsert("dense.txt", &"x\n".repeat(MAX_FILE_BYTES / 2)));
        assert!(index.upsert(
            "a.rs",
            "pub fn x() {}\r\nuse crate::x;\nx x beta\nx beta β\nfn alpha_beta() {}\nalpha\nđọc giải_mã"
        ));
        assert!(index.upsert(
            "b.txt",
            "x beta β\nx x\n=>\nđọc giải_mã\nalpha_beta\nq0 q1 q2 q3 q4 q5 q6 q7 q8 q9 q10 q11 q12 q13 q14 q15\nq16 only"
        ));
        assert!(index.upsert("z.rs", "fn β() {}\nx beta beta\nuse crate::alpha_beta;"));
        for (query, limit) in [
            ("x", 1),
            ("x", MAX_HITS),
            ("x", usize::MAX),
            ("x beta", 0),
            ("x beta", 4),
            ("x beta", MAX_HITS - 1),
            ("x x beta", MAX_HITS),
            ("x β", 8),
            ("beta β", 2),
            ("alpha_beta", 10),
            ("alpha", 10),
            ("đọc", 10),
            ("Đọc", 10),
            ("ải_m", 10),
            ("=>", 10),
            (".*", 10),
            ("", 10),
            (" \t ", 10),
            ("missing", 10),
            ("q0 q1 q2 q3 q4 q5 q6 q7 q8 q9 q10 q11 q12 q13 q14 q15 q16", 32),
        ] {
            assert_eq!(
                index.query(query, limit),
                map_reference(&index, query, limit),
                "query {query:?}, limit {limit}"
            );
        }
        assert_eq!(
            index.query(&"q".repeat(4097), 1),
            map_reference(&index, &"q".repeat(4097), 1)
        );
        let ranked = index.query("x beta", 4);
        let ordered: Vec<_> = ranked
            .iter()
            .map(|hit| (hit.path.as_str(), hit.line, hit.kind))
            .collect();
        assert_eq!(
            ordered,
            [
                ("a.rs", 1, Kind::Symbol),
                ("a.rs", 2, Kind::Dependency),
                ("a.rs", 3, Kind::Text),
                ("a.rs", 4, Kind::Text),
            ]
        );
        assert_eq!(index.query("x x beta", 4), ranked);
        let wide = index.query(
            "q0 q1 q2 q3 q4 q5 q6 q7 q8 q9 q10 q11 q12 q13 q14 q15 q16",
            MAX_HITS,
        );
        assert_eq!(wide.len(), 1);
        assert_eq!((wide[0].path.as_str(), wide[0].line), ("b.txt", 6));
        let empty = Index::default();
        for query in ["x", "=>", "", "β"] {
            assert_eq!(empty.query(query, 32), map_reference(&empty, query, 32));
        }
    }

    #[test]
    fn ranks_declaration_import_and_text_without_duplicate_lines() {
        let mut index = Index::default();
        assert!(index.upsert("a.rs", "// fn decode\ndecode(decode(x));"));
        assert!(index.upsert("b.rs", "    use crate::wire::decode;"));
        assert!(index.upsert("z.rs", "// code\r\npub(crate) async fn decode() {}"));
        let hits = index.query("decode", 10);
        let rows: Vec<_> = hits
            .iter()
            .map(|h| (h.path.as_str(), h.line, h.kind))
            .collect();
        assert_eq!(
            rows,
            [
                ("z.rs", 2, Kind::Symbol),
                ("b.rs", 1, Kind::Dependency),
                ("a.rs", 1, Kind::Text),
                ("a.rs", 2, Kind::Text),
            ]
        );
        assert_eq!(index.query("decode x decode", 3)[2].line, 2);
    }

    #[test]
    fn incremental_rename_update_delete_matches_fresh_build() {
        let mut index = Index::default();
        assert!(index.upsert("old.rs", "fn old_name() {}"));
        assert!(index.upsert("lib.rs", "use crate::old::old_name;"));
        assert!(index.remove("old.rs"));
        assert!(index.upsert("new.rs", "fn new_name() {}"));
        assert!(index.upsert("lib.rs", "use crate::new::new_name;"));
        let mut fresh = Index::default();
        assert!(fresh.upsert("lib.rs", "use crate::new::new_name;"));
        assert!(fresh.upsert("new.rs", "fn new_name() {}"));
        for query in ["old_name", "old", "new_name", "new", "::", "_name"] {
            assert_eq!(index.query(query, 32), fresh.query(query, 32));
        }
        assert!(index.body("old.rs").is_none());
        assert!(!index.upsert("lib.rs", "invalid\0body"));
        assert!(index.query("::", 1).is_empty());
        assert!(index.remove("new.rs"));
        assert!(index.query("new_name", 1).is_empty());
    }

    #[test]
    fn literal_and_unicode_search_are_deterministic_and_bounded() {
        let mut index = Index::default();
        for path in ["z.txt", "a.txt"] {
            assert!(index.upsert(path, &"đọc => giải_mã\n".repeat(40)));
        }
        for query in ["=>", "ải_m"] {
            let hits = index.query(query, usize::MAX);
            assert_eq!(hits.len(), MAX_HITS);
            assert!(hits.iter().enumerate().all(|(i, h)| h.path == "a.txt"
                && h.line == i + 1
                && h.end_line == h.line
                && h.kind == Kind::Literal));
        }
        assert_eq!(index.query("đọc", 1)[0].kind, Kind::Text);
        assert!(index.query(".*", 1).is_empty());
        assert!(index.query(" ", 1).is_empty());
        assert!(index.query("đọc", 0).is_empty());
        assert!(index.query(&"x".repeat(4097), 1).is_empty());
    }

    #[test]
    fn rejected_updates_do_not_leave_stale_entries() {
        let mut index = Index::default();
        assert!(!index.upsert("../a.rs", "bad"));
        let full = "x".repeat(MAX_FILE_BYTES);
        assert!(index.upsert("a.rs", &full));
        assert!(index.upsert("b.rs", &full));
        assert!(!index.upsert("c.rs", "overflow"));
        assert!(!index.upsert("b.rs", &(full + "x")));
        assert!(index.body("b.rs").is_none());
        for i in 1..MAX_FILES {
            assert!(index.upsert(&format!("f{i}.rs"), "text"));
        }
        assert!(!index.upsert("extra.rs", "text"));
        assert!(index.upsert("a.rs", "updated"));
        assert_eq!(index.body("a.rs"), Some("updated"));
    }

    #[test]
    fn rust_raw_name_promotes_payload_not_sigil() {
        let mut index = Index::default();
        let raw = "// 🙂\r\nfn r#type() {}\r\nfn r() {}\nfn r#r() {}";
        assert!(index.upsert("a.rs", "// type"));
        assert!(index.upsert("z.rs", raw));
        assert_eq!(
            index.query("type", 1),
            vec![Hit { path: "z.rs".into(), line: 2, end_line: 2, kind: Kind::Symbol }]
        );
        assert_eq!(index.query("r#type", 1), index.query("type", 1));
        let sigil: Vec<_> = index.query("r", 32).into_iter()
            .map(|hit| (hit.path, hit.line, hit.end_line, hit.kind))
            .collect();
        assert_eq!(sigil, vec![
            (String::from("z.rs"), 3, 3, Kind::Symbol),
            (String::from("z.rs"), 4, 4, Kind::Symbol),
            (String::from("z.rs"), 2, 2, Kind::Text),
        ]);
        for query in ["type", "r#type", "r", "#type", "r type"] {
            assert_eq!(index.query(query, 32), map_reference(&index, query, 32));
        }
        assert_eq!(index.body("z.rs"), Some(raw));
    }

    #[test]
    fn rust_raw_declaration_only_preserves_other_lexical_kinds() {
        let mut index = Index::default();
        let raw = concat!(
            "fn r##type() {}\n",
            "fn r#123() {}\n",
            "fn r# type() {}\n",
            "fn r#\"type\"#() {}\n",
            "// fn r#type() {}\n",
            "let literal = r#\"fn r#type()\"#;\n",
            "r#type();\n",
            "macro_rules! r#match { () => {} }\n",
            "r#match!();\n",
            "pub(crate) async fn r#β() {}\n",
            "use crate::r#type;\n",
            "fn r#_() {}\n",
            "fn r#self() {}\n",
            "fn r#e\u{301}() {}\n",
        );
        assert!(index.upsert("syntax.rs", raw));
        assert!(index.upsert("legacy.py", "def r#type():"));
        assert!(index.upsert("plain.txt", "fn r#type() {}"));
        // The generic lexical keyword list is shared. Non-Rust declaration
        // keywords in a Rust path must not acquire the new raw-name hint.
        assert!(index.upsert("foreign.rs", "def r#type():\nclass r#type {}"));

        // A malformed raw-looking declaration, comment, raw string, body
        // call or non-Rust name must not elevate the payload to a symbol.
        let typed = index.query("type", 32);
        assert!(typed.iter().all(|hit| hit.kind != Kind::Symbol));
        assert_eq!(typed[0], Hit {
            path: "syntax.rs".into(), line: 11, end_line: 11, kind: Kind::Dependency,
        });
        assert!(typed.iter().any(|hit| hit.path == "legacy.py" && hit.kind == Kind::Text));
        assert!(typed.iter().any(|hit| hit.path == "plain.txt" && hit.kind == Kind::Text));
        assert_eq!(typed.iter().filter(|hit| hit.path == "foreign.rs")
            .map(|hit| (hit.line, hit.kind)).collect::<Vec<_>>(),
            vec![(1, Kind::Text), (2, Kind::Text)]);
        let sigil = index.query("r", 32);
        assert!(sigil.iter().any(|hit| hit.path == "legacy.py" && hit.kind == Kind::Symbol));
        assert!(sigil.iter().all(|hit| hit.path != "syntax.rs" || hit.kind != Kind::Symbol));
        assert_eq!(sigil.iter().filter(|hit| hit.path == "foreign.rs")
            .map(|hit| (hit.line, hit.kind)).collect::<Vec<_>>(),
            vec![(1, Kind::Symbol), (2, Kind::Symbol)]);

        assert_eq!(index.query("match", 32), vec![
            Hit { path: "syntax.rs".into(), line: 8, end_line: 8, kind: Kind::Symbol },
            Hit { path: "syntax.rs".into(), line: 9, end_line: 9, kind: Kind::Text },
        ]);
        assert_eq!(index.query("β", 1), vec![
            Hit { path: "syntax.rs".into(), line: 10, end_line: 10, kind: Kind::Symbol },
        ]);
        for (term, line) in [("123", 2), ("_", 12), ("self", 13)] {
            assert_eq!(index.query(term, 1), vec![
                Hit { path: "syntax.rs".into(), line, end_line: line, kind: Kind::Text },
            ]);
        }
        assert!(index.query("e", 32).iter().all(|hit| hit.kind != Kind::Symbol));
        for query in ["type", "r#type", "r", "match", "β", "123", "=>", "e"] {
            assert_eq!(index.query(query, 32), map_reference(&index, query, 32));
        }
        assert_eq!(index.body("syntax.rs"), Some(raw));
    }
}
