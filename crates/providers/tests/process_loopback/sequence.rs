//! Keep a test-only sequence across isolated paired-browser CLI launches.
//! Only use the runner's dedicated temporary sibling. No provider state,
//! project writes, messages, or caller-selected filenames are involved.
use super::*;
use std::{path::PathBuf, sync::OnceLock};

struct Sequence {
    session: String,
    turn: String,
    prior: String,
}

static ACTIVE: OnceLock<Sequence> = OnceLock::new();

/// Each receipt is an empty exclusive file. The non-browser protocol
/// tests need neither a home directory nor a shared marker.
pub(super) fn bind(request: &mut Value) {
    let Some(home) = env::var_os("CODEX_HOME").map(PathBuf::from) else {
        return;
    };
    if home.file_name().and_then(|v| v.to_str()) != Some("codex-loopback-history") {
        return;
    }
    let cwd = env::current_dir().unwrap();
    assert_eq!(cwd.file_name().unwrap(), "Dreaming demo β");
    assert_eq!(home.parent(), cwd.parent());
    assert_eq!(home.canonicalize().unwrap(), home);
    let resume = request["method"] == "thread/resume";
    let mut session = 0;
    if resume {
        session = request["params"]["threadId"]
            .as_str()
            .unwrap()
            .strip_prefix("native%3Athread.")
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert!(home.join(format!("{session}.0")).is_file());
        request["params"]["threadId"] = json!(THREAD);
    }
    for index in 0..256 {
        let (scope, version) = if resume { (session, index) } else { (index, 0) };
        match fs::File::create_new(home.join(format!("{scope}.{version}"))) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            other => other.unwrap(),
        };
        assert_eq!(resume, version > 0);
        assert!(ACTIVE
            .set(Sequence {
                session: format!("{THREAD}.{scope}"),
                turn: format!("{TURN}.{version}"),
                prior: format!("{TURN}.{}", version.saturating_sub(1)),
            })
            .is_ok());
        return;
    }
    panic!("fixture history full");
}

pub(super) fn map(frame: &mut Value, outbound: bool) {
    let Some(sequence) = ACTIVE.get() else { return };
    for (path, logical, wire) in [
        ("/result/thread/id", THREAD, &sequence.session),
        ("/params/threadId", THREAD, &sequence.session),
        ("/result/thread/turns/0/id", TURN, &sequence.prior),
        ("/result/turn/id", TURN, &sequence.turn),
        ("/params/turn/id", TURN, &sequence.turn),
        ("/params/turnId", TURN, &sequence.turn),
    ] {
        let Some(v) = frame.pointer_mut(path) else {
            continue;
        };
        let (from, to) = if outbound {
            (logical, wire.as_str())
        } else {
            (wire.as_str(), logical)
        };
        if v.as_str() == Some(from) {
            *v = json!(to);
        }
    }
}
