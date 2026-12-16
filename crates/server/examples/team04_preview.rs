//! Six synthetic Team 04 consumer checks. No inputs other than the CLI lane
//! selector, and no product, file, network, auth, storage or provider link.
#![allow(dead_code)] // Included cores have APIs outside these six small fixtures.
#[path = "../src/context/agent_memory.rs"]
mod agent_memory;
#[path = "../src/context/compaction.rs"]
mod compaction;
#[path = "../src/context/experience.rs"]
mod experience;
#[path = "../src/context/program_syntax.rs"]
mod program_syntax;
#[path = "../src/context/project_memory.rs"]
mod project_memory;
#[path = "../src/context/retrieval_v2.rs"]
mod retrieval_v2;

use std::process::ExitCode;

const PATH: &str = "src/codec.rs";
const ORIGINAL: &[u8] = b"// fixture\nfn decode_frame() {}\r\n";
const CHANGED: &[u8] = b"// changed\nfn decode_frame() {}\r\n";

fn corpus(bytes: &[u8]) -> retrieval_v2::Source<'_> {
    retrieval_v2::Source { path: PATH, bytes }
}

fn retrieval_corpus<'a>(sources: &'a [retrieval_v2::Source<'a>]) -> retrieval_v2::Corpus<'a> {
    retrieval_v2::Corpus {
        stamp: retrieval_v2::Stamp {
            workspace: "fixture-workspace",
            grant_epoch: 4,
            revision: 7,
        },
        allowed_paths: &[PATH],
        sources,
    }
}

fn query() -> retrieval_v2::Query<'static> {
    retrieval_v2::Query {
        mode: retrieval_v2::Mode::Name,
        needle: "decode_frame",
        within: Some(PATH),
        hit_limit: 1,
        byte_limit: 96,
    }
}

fn retrieval() -> (String, &'static str) {
    use retrieval_v2::{Error, Index, Reason};
    let same = [corpus(ORIGINAL)];
    let changed = [corpus(CHANGED)];
    let initial = retrieval_corpus(&same);
    let index = Index::build(initial, None).unwrap();
    let pack = index.query(initial, query()).unwrap();
    assert_eq!(pack.spans.len(), 1);
    let span = &pack.spans[0];
    assert_eq!(span.reason, Reason::ExactName);
    assert_eq!((span.path, span.line), (PATH, 2));
    assert_eq!(span.text, "fn decode_frame() {}\r\n");
    assert_eq!(&ORIGINAL[span.bytes.clone()], span.text.as_bytes());
    assert!(matches!(
        index.query(retrieval_corpus(&changed), query()),
        Err(Error::StaleCorpus)
    ));
    (
        format!("span={}:{}", span.path, span.line),
        "changed_bytes=stale",
    )
}

fn syntax() -> (String, &'static str) {
    use program_syntax::{rust_hints, HintKind, Refused};
    let code = "/* fn decoy() {} */\npub fn\n r#type() {}\nuse crate::api;";
    let hints = rust_hints(code).unwrap();
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0].kind, HintKind::Function);
    assert_eq!(hints[1].kind, HintKind::Import);
    assert_eq!(
        (hints[0].spelling, hints[1].spelling),
        ("r#type", "crate::api")
    );
    for row in &hints {
        assert_eq!(&code[row.name.clone()], row.spelling);
    }
    assert_eq!(
        rust_hints("fn ready() {} /* unfinished"),
        Err(Refused::Incomplete)
    );
    (
        format!("hints={},{}", hints[0].spelling, hints[1].spelling),
        "incomplete=refused",
    )
}

fn compacted() -> (String, &'static str) {
    use compaction::{compact, Group, GroupKind, Reject, Role, Source, Stamp};
    // These are fixed binding labels, not a fresh file hash or authority.
    const SNAPSHOT: &str =
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const GRANT: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SPEC: &str = "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    let files = [corpus(ORIGINAL)];
    let initial = retrieval_corpus(&files);
    let index = retrieval_v2::Index::build(initial, None).unwrap();
    let pack = index.query(initial, query()).unwrap();
    assert_eq!(pack.spans.len(), 1);
    let span = &pack.spans[0];
    let line = u32::try_from(span.line).unwrap();
    let stamp = Stamp {
        workspace: pack.stamp.workspace,
        snapshot_revision: pack.stamp.revision,
        snapshot_digest: SNAPSHOT,
        grant_epoch: pack.stamp.grant_epoch,
        grant_digest: GRANT,
        spec_ref: "fixture-spec",
        spec_revision: 2,
        spec_digest: SPEC,
        recipient: "fixture-engineer",
        role: Role::Engineer,
        channel: "fixture-room",
        turn: "fixture-turn",
        generation: 8,
    };
    let excerpt = Group {
        id: "fixture-span",
        kind: GroupKind::Excerpt,
        source: Source::Excerpt {
            path: span.path,
            first_line: line,
            last_line: line,
            digest: SNAPSHOT,
            snapshot_digest: SNAPSHOT,
        },
        text: span.text,
    };
    let optional = Group {
        id: "fixture-optional",
        kind: GroupKind::Turn,
        source: Source::Turn {
            turn: "fixture-older-turn",
            channel: stamp.channel,
            digest: GRANT,
        },
        text: "Synthetic optional history.",
    };
    let only = compact(&stamp, &stamp, &[excerpt], 4096).unwrap();
    let cap = only.encoded(&stamp).unwrap().len();
    let prepared = compact(&stamp, &stamp, &[excerpt, optional], cap).unwrap();
    let payload = prepared.encoded(&stamp).unwrap();
    let omitted = prepared.omitted(&stamp).unwrap();
    assert_eq!(omitted, 1);
    assert_eq!(payload.len(), cap);
    assert!(payload.contains(r#""id":"fixture-span""#));
    assert!(payload.contains(r#"fn decode_frame() {}\r\n"#));
    assert!(!payload.contains("fixture-optional"));
    let changed = Stamp {
        spec_revision: 3,
        ..stamp
    };
    assert_eq!(prepared.encoded(&changed), Err(Reject::Stale));
    assert_eq!(prepared.omitted(&changed), Err(Reject::Stale));
    (
        format!("retained={}:omitted={omitted}", excerpt.id),
        "changed_spec=stale",
    )
}

fn project() -> (String, &'static str) {
    use project_memory::{
        Audience, Draft, Member, Namespace, ProjectMemory, Refusal, Role, Source, SourceKind,
    };
    let namespace = Namespace {
        tenant: "fixture-tenant".into(),
        project: "fixture-project".into(),
    };
    let member = |actor: &str, role| Member {
        namespace: namespace.clone(),
        actor: actor.into(),
        epoch: 4,
        role,
    };
    let steward = member("fixture-steward", Role::Steward);
    let contributor = member("fixture-contributor", Role::Contributor);
    let reader = member("fixture-reader", Role::Reader);
    let draft = Draft {
        id: "codec-test".into(),
        body: "Use one deterministic codec fixture.".into(),
        source: Source {
            namespace,
            atom: "fixture-atom".into(),
            revision: 3,
            kind: SourceKind::VerifiedProjectObservation,
            max_audience: Audience::Members,
            consent_until: 12,
        },
        audience: Audience::Members,
        expires_at: 10,
    };
    let mut ledger = ProjectMemory::new(&steward).unwrap();
    let mut private = draft.clone();
    private.source.kind = SourceKind::PrivateHistory;
    assert_eq!(ledger.propose(&steward, &private, 1), Err(Refusal::Denied));
    ledger.propose(&contributor, &draft, 1).unwrap();
    assert!(ledger.project(&reader, 1, 1024).unwrap().is_empty());
    assert_eq!(
        ledger.approve(&contributor, &draft, 1),
        Err(Refusal::Denied)
    );
    ledger.approve(&steward, &draft, 2).unwrap();
    let rows = ledger.project(&reader, 2, 1024).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        (row.id, row.body, row.source_atom),
        (
            draft.id.as_str(),
            draft.body.as_str(),
            draft.source.atom.as_str()
        )
    );
    assert_eq!((row.source_revision, row.expires_at), (3, 10));
    assert!(row.source_kind == SourceKind::VerifiedProjectObservation);
    let published = format!("published={}", row.id);
    ledger
        .withdraw_source(&steward, &draft.source.atom, 3)
        .unwrap();
    assert!(ledger.project(&reader, 3, 1024).unwrap().is_empty());
    let reidentified = Draft {
        id: "new-record".into(),
        ..draft
    };
    assert_eq!(
        ledger.propose(&contributor, &reidentified, 3),
        Err(Refusal::Retired)
    );
    (published, "withdrawn=retired")
}

fn agent() -> (String, &'static str) {
    use agent_memory::{AgentMemory, AgentScope, Basis, Draft, FixturePolicy, Refusal, Retention};
    let scope = AgentScope::new(11, 21, 31, 41).unwrap();
    let writer = FixturePolicy::new(scope, 51, 4)
        .unwrap()
        .with_agent_continuity();
    let reader = FixturePolicy::new(scope, 52, 4).unwrap();
    let mut memory = AgentMemory::new(writer);
    let draft = Draft {
        id: 42,
        text: "codec synthetic marker",
        basis: Basis::OwnerConfirmed,
        retention: Retention::AgentPrivate,
        observed_at: 1,
        expires_at: 5,
    };
    memory.admit(writer, draft, 1).unwrap();
    let disabled = memory.prepare(reader, "codec", 1, 2).unwrap();
    assert!(memory.release(disabled, reader, 2).unwrap().is_empty());
    let reader = reader.with_agent_continuity();
    let prepared = memory.prepare(reader, "codec", 1, 2).unwrap();
    let hits = memory.release(prepared, reader, 2).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].id, hits[0].basis), (42, Basis::OwnerConfirmed));
    let liveness = format!("liveness={}:owner-confirmed", hits[0].id);
    let prepared = memory.prepare(reader, "codec", 1, 4).unwrap();
    assert_eq!(
        memory.release(prepared, reader, 5).err(),
        Some(Refusal::StaleSelection)
    );
    (liveness, "expired=stale")
}

fn experience_check() -> (String, &'static str) {
    use experience::{Candidate, Evidence, Experience, Id, Reject, Scope};
    let id = |n| Id::new(n).unwrap();
    let scope = Scope {
        owner: id(1),
        workspace: id(2),
        actor: id(3),
        instance: id(4),
    };
    let candidate = Candidate {
        source: id(7),
        published: id(11),
        evidence: Evidence::Hypothesis,
        expires_at: 9,
    };
    let mut ledger = Experience::new(scope);
    assert_eq!(
        ledger.observe(scope, 0, 1, candidate),
        Err(Reject::Disabled)
    );
    let version = ledger.set_enabled(scope, 0, true).unwrap().version;
    let hypothesis = ledger.observe(scope, version, 1, candidate).unwrap();
    assert_eq!(
        ledger.approve(
            scope,
            version,
            1,
            hypothesis.candidate.review_target(hypothesis.version),
            id(12)
        ),
        Err(Reject::Unreviewable)
    );
    let verified = Candidate {
        evidence: Evidence::VerifiedObservation(id(13)),
        ..candidate
    };
    let current = ledger
        .amend(scope, version, 2, hypothesis.version, verified)
        .unwrap();
    let reviewed = ledger
        .approve(
            scope,
            version,
            2,
            current.candidate.review_target(current.version),
            id(12),
        )
        .unwrap();
    let advisory = ledger
        .advisory(scope, version, 2, candidate.source, candidate.published)
        .unwrap();
    assert_eq!(reviewed, advisory);
    assert_eq!((advisory.version, advisory.review), (3, Some(id(12))));
    ledger
        .forget(scope, version, 3, candidate.source, Some(advisory.version))
        .unwrap();
    assert_eq!(
        ledger.advisory(scope, version, 3, candidate.source, candidate.published),
        Err(Reject::Retired)
    );
    assert_eq!(
        ledger.observe(scope, version, 3, verified),
        Err(Reject::Retired)
    );
    (
        format!(
            "advisory=source{}:head{}",
            advisory.candidate.source, advisory.version
        ),
        "forgotten=retired",
    )
}

type Run = fn() -> (String, &'static str);
const LANES: &[(&str, Run)] = &[
    ("13", retrieval),
    ("14", syntax),
    ("16", compacted),
    ("17", project),
    ("25", agent),
    ("45", experience_check),
];

fn show(lane: &str, run: Run) {
    let (positive, refusal) = run();
    println!("TEAM04\t{lane}\toffline-fixture\t{positive}\t{refusal}");
}

fn usage() -> ExitCode {
    eprintln!("usage: team04_preview [13|14|16|17|25|45|all]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if args.next().is_some() {
        return usage();
    }
    let mode = match mode.as_ref() {
        None => "all",
        Some(mode) => match mode.to_str() {
            Some(mode) => mode,
            None => return usage(),
        },
    };
    if mode == "all" {
        for &(lane, run) in LANES {
            show(lane, run);
        }
    } else if let Some(&(_, run)) = LANES.iter().find(|&&(lane, _)| lane == mode) {
        show(mode, run);
    } else {
        return usage();
    }
    ExitCode::SUCCESS
}
