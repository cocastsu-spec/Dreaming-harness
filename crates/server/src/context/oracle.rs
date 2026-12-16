//! Paired, synthetic retrieval check. The selector would edit the first
//! returned path. It does not write files or estimate a provider's error rate.
use super::{Kind, Scope, Snapshot, SnapshotBuilder};

const K: usize = 2;
const FILES: &[(&str, &str)] = &[
    (
        "src/app.rs",
        "use crate::wire::decode_frame;\n\
         use crate::billing::round_total;\n\
         fn run() {\n    decode_frame();\n    round_total();\n}",
    ),
    ("src/billing.rs", "pub fn round_total() {}"),
    (
        "src/controller.rs",
        "use crate::queue::enqueue;\npub fn submit() {\n    enqueue();\n}",
    ),
    (
        "src/log.rs",
        "use crate::wire::encode_frame;\nfn record() {\n    encode_frame();\n}",
    ),
    ("src/notify.rs", "use crate::transport::send_packet;"),
    ("src/queue.rs", "pub fn enqueue() {}"),
    ("src/transport.rs", "pub fn send_packet() {}"),
    (
        "src/wire.rs",
        "pub fn decode_frame() {}\npub fn encode_frame() {}",
    ),
];

// Query, independently labelled target file and exact one-based line.
// Include a caller-side change (fix an import, NOT the definition), as
// well as unambiguous controls. Neither ranker receives these labels.
const CASES: &[(&str, &str, usize)] = &[
    ("decode_frame", "src/wire.rs", 1),
    ("round_total", "src/billing.rs", 1),
    ("enqueue", "src/queue.rs", 1),
    ("send_packet", "src/transport.rs", 1),
    ("encode_frame", "src/log.rs", 1),
    ("run", "src/app.rs", 3),
    ("submit", "src/controller.rs", 2),
    ("record", "src/log.rs", 2),
];

type Location = (String, usize);

// A reproducible control, not a measurement of an older Dreaming binary.
// As in Snapshot::pack, take K candidates BEFORE applying the byte cap.
fn grep(query: &str, mut remaining: usize) -> Vec<Location> {
    let mut hits = Vec::new();
    for &(path, text) in FILES {
        for (n, line) in text.lines().enumerate() {
            if line
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == query)
            {
                hits.push((path, n + 1, line));
            }
        }
    }
    hits.sort_unstable();
    hits.into_iter()
        .take(K)
        .filter_map(|(path, n, line)| {
            remaining = remaining.checked_sub(path.len() + line.len())?;
            Some((path.to_owned(), n))
        })
        .collect()
}

fn candidate(snapshot: &Snapshot, grant: &Scope, query: &str, budget: usize) -> Vec<Location> {
    let pack = snapshot.pack(grant, 42, query, K, budget).unwrap();
    assert!(pack.entries.len() <= K);
    let mut charged = 0;
    let mut received = Vec::new();
    for entry in pack.entries {
        // Check what actually made it into the pack against the seed,
        // independently of the index's matches or the snapshot's bodies.
        let (_, text) = FILES
            .iter()
            .find(|(path, _)| *path == entry.path)
            .expect("out of scope");
        assert_eq!(entry.first_line, entry.last_line);
        assert_eq!(
            text.lines().nth(entry.first_line - 1),
            Some(entry.body.as_str())
        );
        let expected_reason = if entry.body.starts_with("use ") {
            Kind::Dependency
        } else if entry.body.contains("fn ") {
            Kind::Symbol
        } else {
            Kind::Text
        };
        assert_eq!(entry.reason, expected_reason);
        charged += entry.path.len() + entry.body.len();
        received.push((entry.path, entry.first_line));
    }
    assert!(charged <= budget);
    received
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Score {
    recall_hits: usize,
    wrong_file_proxy: usize,
    abstentions: usize,
}

fn grade(cases: &[(&str, &str, usize)], served: &[Vec<Location>]) -> Score {
    assert_eq!(cases.len(), served.len());
    let mut score = Score::default();
    for (&(_, target, line), hits) in cases.iter().zip(served) {
        if hits.iter().any(|(p, n)| p == target && *n == line) {
            score.recall_hits += 1;
        }
        match hits.first() {
            None => score.abstentions += 1,
            Some((p, _)) if p != target => score.wrong_file_proxy += 1,
            _ => {}
        }
    }
    score
}

#[test]
fn second_hit_is_recalled_but_not_selected_and_abstention_is_not_a_hit() {
    let cases = [("symbol", "a.rs", 2); 3];
    let served = [
        vec![("b.rs".into(), 1), ("a.rs".into(), 2)],
        vec![],
        vec![("a.rs".into(), 3)],
    ];
    assert_eq!(
        grade(&cases, &served),
        Score {
            recall_hits: 1,
            wrong_file_proxy: 1,
            abstentions: 1,
        }
    );
}

#[test]
fn equal_budget_recall_and_wrong_file_selection_proxy() {
    let paths: Vec<_> = FILES.iter().map(|f| f.0).collect();
    let grant = Scope::new("fixture", 1, &paths).unwrap();
    let mut builder = SnapshotBuilder::new(grant.clone(), 42);
    for &(path, text) in FILES.iter().rev() {
        assert!(builder.upsert(path, text));
    }
    assert!(!builder.upsert("src/absent.rs", "pub fn decode_frame() { /* denied */ }"));
    let snapshot = builder.freeze();

    // Charge path + body UTF-8 bytes, not tokens. At 48 bytes a second
    // hit often cannot fit; at 96 both fit. Same corpus, queries and K.
    for budget in [48, 96] {
        let control: Vec<_> = CASES.iter().map(|c| grep(c.0, budget)).collect();
        let ranked: Vec<_> = CASES
            .iter()
            .map(|c| candidate(&snapshot, &grant, c.0, budget))
            .collect();
        let a = grade(CASES, &control);
        let b = grade(CASES, &ranked);
        eprintln!(
            "synthetic n={} k={K} path+body bytes={budget} grep={a:?} pack={b:?}",
            CASES.len()
        );
        assert_eq!((a.abstentions, b.abstentions), (0, 0));
        assert!(b.recall_hits > a.recall_hits);
        assert!(b.wrong_file_proxy < a.wrong_file_proxy);
    }
}
