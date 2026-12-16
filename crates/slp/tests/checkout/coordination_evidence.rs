//! Real Git and Mission reducer; synthetic role decisions and test oracle.
//! No network, provider session, hidden executable or automatic approval.
use super::{mission::Repository, *};
use dreaming_slp::{
    coordination_evidence::*, Action::*, Criterion, Error, Evidence, ManifestPin, Mission,
    TaskSpec, Verdict,
};

fn pin() -> ManifestPin {
    ManifestPin {
        profile_id: "fixture".into(),
        profile_version: 1,
        manifest_digest: sha256(b"pin"),
    }
}

fn act(m: &mut Mission, actor: &str, a: dreaming_slp::Action) {
    m.apply(actor, m.revision(), a).unwrap();
}

// Two independent edits to separate files merge cleanly. Their composition
// may still violate the held-out min(requested, cap) >= threshold rule.
struct Case {
    repo: Repo,
    running: Mission,
    handed: Mission,
    integrated: Mission,
    before: Readback,
    after: Readback,
    merged: Readback,
    delivery: Delivery,
}

impl Case {
    fn new(cap: u8) -> Self {
        let mut repo = Repo::new();
        repo.commit(&repo.main, "requested.txt", b"2\n");
        repo.base = repo.commit(&repo.main, "cap.txt", b"10\n");
        let mut m = Mission::new("mission%3A".into(), "settings".into(), "lead".into(), 2).unwrap();
        act(&mut m, "lead", Start { manifest: pin() });
        let check = || {
            vec![Criterion {
                id: "smoke".into(),
                oracle: "fixture".into(),
                expected: "ok".into(),
            }]
        };
        let tasks = ["request", "limit"].map(|id| TaskSpec {
            id: id.into(),
            objective: id.into(),
            dependencies: vec![],
            criteria: check(),
        });
        act(
            &mut m,
            "lead",
            Plan {
                tasks: tasks.into(),
                integration: check(),
            },
        );
        for id in ["request", "limit"] {
            act(
                &mut m,
                "lead",
                Assign {
                    task: id.into(),
                    engineer: id.into(),
                    worktree: id.into(),
                    manifest: pin(),
                },
            );
        }
        let delivery = Delivery {
            transport: Transport::Consumed,
            mission: m.id().into(),
            generation: m.generation(),
            task: "request".into(),
            attempt: m.task("request").unwrap().attempt_id.clone(),
            intent: m.pending()["request"].clone(),
            sender: "peer".into(),
            recipient: "request".into(),
            grant_epoch: 1,
            message_id: "q".into(),
            payload_digest: sha256(b"new request"),
            requirement_digest: sha256(&[3]),
            receipt: sha256(b"transport"),
        };

        let tree = repo.tree("request");
        let scope = Checkout {
            actor: "request",
            intent_id: &delivery.intent,
            ..repo.scope(&tree, "request")
        };
        let before = scope.capture(&repo.base, &repo.base).unwrap();
        let a = repo.commit(&tree, "requested.txt", b"3\n");
        let after = scope.capture(&repo.base, &a).unwrap();
        let second = repo.tree("limit");
        let b = repo.commit(&second, "cap.txt", format!("{cap}\n").as_bytes());
        let limit = repo
            .scope(&second, "limit")
            .capture(&repo.base, &b)
            .unwrap();
        let input = BTreeMap::from([
            ("request".to_owned(), after.artifact.clone()),
            ("limit".to_owned(), limit.artifact),
        ]);
        let mut running = None;
        for (id, art) in &input {
            if id == "request" {
                running = Some(m.clone());
            }
            let attempt_id = m.task(id).unwrap().attempt_id.clone();
            act(
                &mut m,
                id,
                Submit {
                    task: id.clone(),
                    attempt_id,
                    artifact: art.clone(),
                },
            );
        }
        let handed = m.clone();
        for (id, art) in &input {
            let attempt_id = m.task(id).unwrap().attempt_id.clone();
            act(
                &mut m,
                "lead",
                RequestReview {
                    task: id.clone(),
                    reviewer: "local-reviewer".into(),
                    checkout: "review".into(),
                    manifest: pin(),
                    artifact: art.clone(),
                },
            );
            act(
                &mut m,
                "local-reviewer",
                Review {
                    task: id.clone(),
                    attempt_id,
                    artifact: art.clone(),
                    verdict: Verdict::Pass {
                        evidence: vec![Evidence {
                            criterion: "smoke".into(),
                            artifact: art.clone(),
                            receipt: sha256(id.as_bytes()),
                        }],
                    },
                },
            );
            act(
                &mut m,
                "lead",
                Accept {
                    task: id.clone(),
                    artifact: art.clone(),
                },
            );
        }
        let joined = format!("slp-{}", "c".repeat(64));
        act(
            &mut m,
            "lead",
            Stage {
                writer: "writer".into(),
                worktree: joined.clone(),
                manifest: pin(),
            },
        );
        // Use the host broker so registration pins both the private branch
        // and its original HEAD. Keep each checkout inside this case's root.
        let data = repo.root.join("data");
        fs::create_dir(&data).unwrap();
        let broker = Repository {
            executable: &repo.git,
            root: &repo.main,
            data: &data,
        };
        let work = broker.tree(&joined, &repo.base, true).unwrap();
        let commit = broker.merge(&work, &[a, b]).unwrap();
        let pins = input
            .iter()
            .map(|(id, artifact)| {
                (
                    id.clone(),
                    Accepted {
                        base_commit: &repo.base,
                        artifact,
                    },
                )
            })
            .collect();
        let merged = repo
            .scope(&work.path, &work.branch)
            .staging(&repo.base, &commit, &pins)
            .unwrap();
        act(
            &mut m,
            "writer",
            Staged {
                inputs: input,
                artifact: merged.artifact.clone(),
            },
        );
        act(
            &mut m,
            "lead",
            RequestIntegrationReview {
                reviewer: "independent".into(),
                checkout: "detached".into(),
                manifest: pin(),
                artifact: merged.artifact.clone(),
            },
        );
        Self {
            repo,
            running: running.unwrap(),
            handed,
            integrated: m,
            before,
            after,
            merged,
            delivery,
        }
    }
    fn changed(&self, d: &Delivery) -> Trace {
        let mut tr = Trace::delivered(&self.running, Some(d), &self.before).unwrap();
        tr.decide(
            &self.running,
            Some(d),
            "request",
            Decision::Adopt,
            &sha256(b"choice"),
        )
        .unwrap();
        tr.record_change(&self.running, &self.handed, Some(d), &self.after)
            .unwrap();
        tr
    }
    fn oracle(&self) -> Rule<'_> {
        Rule {
            repo: &self.repo,
            threshold: 3,
            actor: "independent",
            calls: vec![],
            fault: None,
        }
    }
}

struct Rule<'a> {
    repo: &'a Repo,
    threshold: u8,
    actor: &'a str,
    calls: Vec<Subject>,
    fault: Option<Error>,
}
impl IndependentOracle for Rule<'_> {
    fn actor(&self) -> &str {
        self.actor
    }
    fn check(&mut self, c: Challenge<'_>) -> Result<Observation, Error> {
        self.calls.push(c.subject);
        if c.requirement_digest != sha256(&[self.threshold]) {
            return Err(Error::Stale);
        }
        let inspect = |name: &str| {
            self.repo
                .run(
                    &self.repo.main,
                    &["show", &format!("{}:{name}.txt", c.artifact.commit)],
                )
                .parse::<u8>()
                .unwrap()
        };
        let matched = inspect("requested").min(inspect("cap")) >= self.threshold;
        let mut obs = Observation {
            ticket: c.ticket.into(),
            artifact: c.artifact.clone(),
            receipt: sha256(format!("{}:{matched}", c.ticket).as_bytes()),
            matched,
        };
        if c.subject == Subject::Merged {
            match self.fault {
                Some(Error::Conflict) => obs.ticket = sha256(b"previous review"),
                Some(Error::Duplicate) => obs.receipt = sha256(b"transport")[7..].into(),
                Some(Error::Stale) => obs.artifact.digest = sha256(b"foreign candidate"),
                Some(Error::MissingReceipt) => obs.receipt.clear(),
                Some(e) => return Err(e),
                None => {}
            }
        }
        Ok(obs)
    }
}

#[test]
fn consumed_replied_or_declined_is_not_an_effect() {
    let c = Case::new(5);
    assert!(matches!(
        Trace::delivered(&c.running, None, &c.before),
        Err(Error::Denied)
    ));
    for transport in [
        Transport::Delivered,
        Transport::Consumed,
        Transport::Replied,
    ] {
        let d = Delivery {
            transport,
            ..c.delivery.clone()
        };
        let mut tr = Trace::delivered(&c.running, Some(&d), &c.before).unwrap();
        assert_eq!(
            tr.record_change(&c.running, &c.handed, Some(&d), &c.after),
            Err(Error::MissingReceipt)
        );
        assert_eq!(
            tr.decide(
                &c.running,
                Some(&d),
                "request",
                Decision::Adopt,
                &d.receipt[7..]
            ),
            Err(Error::MissingReceipt)
        );
        assert_eq!(
            tr.decide(&c.running, Some(&d), "peer", Decision::Adopt, &sha256(b"x")),
            Err(Error::Denied)
        );
        tr.decide(
            &c.running,
            Some(&d),
            "request",
            Decision::Decline,
            &sha256(b"explicit"),
        )
        .unwrap();
        assert_eq!(
            tr.decide(
                &c.running,
                Some(&d),
                "request",
                Decision::Adopt,
                &sha256(b"later")
            ),
            Err(Error::Duplicate)
        );
        assert_eq!(
            tr.record_change(&c.running, &c.handed, Some(&d), &c.after),
            Err(Error::MissingReceipt)
        );
        let mut oracle = c.oracle();
        assert!(matches!(
            tr.verify(&c.integrated, Some(&d), &c.merged, &mut oracle),
            Err(Error::MissingReceipt)
        ));
        assert!(oracle.calls.is_empty());
    }
}

#[test]
fn clean_merge_can_break_the_hidden_rule() {
    let c = Case::new(2);
    let mut rule = c.oracle();
    let tr = c.changed(&c.delivery);
    let proof = tr
        .verify(&c.integrated, Some(&c.delivery), &c.merged, &mut rule)
        .unwrap();
    assert_eq!(proof.outcome, Outcome::LostAtMerge);
    assert_eq!(
        rule.calls,
        [Subject::Before, Subject::Handback, Subject::Merged]
    );
    assert_eq!(c.integrated.integration_rounds(), 1);
    assert_eq!(c.integrated.task("request").unwrap().review_rounds(), 1);
}

#[test]
fn only_a_pinned_negative_to_positive_transition_surviving_merge_is_verified() {
    let c = Case::new(5);
    let mut rule = c.oracle();
    for (threshold, expected) in [
        (2, Outcome::AlreadySatisfied),
        (3, Outcome::Verified),
        (4, Outcome::NotImplemented),
    ] {
        rule.threshold = threshold;
        let d = Delivery {
            requirement_digest: sha256(&[threshold]),
            ..c.delivery.clone()
        };
        let proof = c
            .changed(&d)
            .verify(&c.integrated, Some(&d), &c.merged, &mut rule)
            .unwrap();
        assert_eq!(proof.outcome, expected);
        assert_eq!(proof.candidate, &c.merged.artifact);
        assert!(proof.audit_digest.starts_with("sha256:"));
    }
    assert_eq!(rule.calls.len(), 9);
}

#[test]
fn reused_provenance_receipt_fails_before_oracle_even_with_prefix_alias() {
    let mut c = Case::new(5);
    // The trusted adapter accidentally records the before receipt again for
    // the handback, but with the other valid spelling of the same digest.
    c.after.receipt = c.before.receipt.trim_start_matches("sha256:").into();
    let mut rule = c.oracle();
    let tr = c.changed(&c.delivery);
    assert!(matches!(
        tr.verify(&c.integrated, Some(&c.delivery), &c.merged, &mut rule),
        Err(Error::Duplicate)
    ));
    assert!(rule.calls.is_empty());
}

#[test]
fn stale_changed_revoked_or_closed_review_never_calls_the_oracle() {
    let c = Case::new(5);
    let mut rule = c.oracle();
    let d = &c.delivery;
    let tr = c.changed(d);
    for bad in [
        Delivery {
            grant_epoch: 2,
            ..d.clone()
        },
        Delivery {
            requirement_digest: sha256(b"new spec"),
            ..d.clone()
        },
        Delivery {
            intent: sha256(b"other"),
            ..d.clone()
        },
        Delivery {
            message_id: "other".into(),
            ..d.clone()
        },
    ] {
        assert!(matches!(
            tr.verify(&c.integrated, Some(&bad), &c.merged, &mut rule),
            Err(Error::Stale)
        ));
    }
    assert!(matches!(
        tr.verify(&c.integrated, None, &c.merged, &mut rule),
        Err(Error::Denied)
    ));
    assert!(matches!(
        tr.verify(&c.integrated, Some(d), &c.after, &mut rule),
        Err(Error::Stale)
    ));
    let mut closed = c.integrated.clone();
    act(
        &mut closed,
        "independent",
        ReviewIntegration {
            artifact: c.merged.artifact.clone(),
            verdict: Verdict::RequestChanges {
                finding: "new rule".into(),
            },
        },
    );
    assert!(tr.verify(&closed, Some(d), &c.merged, &mut rule).is_err());
    let mut stopped = c.integrated.clone();
    act(&mut stopped, "lead", Stop);
    assert!(matches!(
        tr.verify(&stopped, Some(d), &c.merged, &mut rule),
        Err(Error::Stale)
    ));
    rule.actor = "request";
    assert!(matches!(
        tr.verify(&c.integrated, Some(d), &c.merged, &mut rule),
        Err(Error::Denied)
    ));
    assert!(rule.calls.is_empty());
}

#[test]
fn no_cached_pass_on_unavailable_or_misbound_attestations() {
    let c = Case::new(5);
    let mut rule = c.oracle();
    let tr = c.changed(&c.delivery);
    let verify = |r: &mut Rule| tr.verify(&c.integrated, Some(&c.delivery), &c.merged, r);
    assert_eq!(verify(&mut rule).unwrap().outcome, Outcome::Verified);
    for fault in [
        Error::Unavailable,
        Error::Duplicate,
        Error::Stale,
        Error::Conflict,
        Error::MissingReceipt,
    ] {
        rule.fault = Some(fault);
        assert_eq!(
            verify(&mut rule).unwrap_err(),
            if fault == Error::Conflict {
                Error::Stale
            } else {
                fault
            }
        );
    }
    assert_eq!(rule.calls.len(), 18);
}

#[test]
fn resume_preserves_attempt_but_invalidates_the_consumed_intent() {
    let c = Case::new(5);
    let d = &c.delivery;
    let mut tr = Trace::delivered(&c.running, Some(d), &c.before).unwrap();
    tr.decide(
        &c.running,
        Some(d),
        &d.recipient,
        Decision::Adopt,
        &sha256(b"decision"),
    )
    .unwrap();
    let mut m = c.running.clone();
    act(
        &mut m,
        &d.recipient,
        Wait {
            task: d.task.clone(),
            attempt_id: d.attempt.clone(),
            reason: "clarification".into(),
        },
    );
    act(
        &mut m,
        "lead",
        Resume {
            task: d.task.clone(),
        },
    );
    assert_eq!(d.attempt, m.task(&d.task).unwrap().attempt_id);
    assert_ne!(d.intent, m.pending()[&d.task]);
    let before_submit = m.clone();
    act(
        &mut m,
        &d.recipient,
        Submit {
            task: d.task.clone(),
            attempt_id: d.attempt.clone(),
            artifact: c.after.artifact.clone(),
        },
    );
    assert_eq!(
        tr.record_change(&before_submit, &m, Some(d), &c.after),
        Err(Error::Stale)
    );
    assert_eq!(
        tr.record_change(&c.running, &m, Some(d), &c.after),
        Err(Error::Stale)
    );
}

#[test]
fn reopening_review_requires_new_oracle_receipts_even_on_the_same_commit() {
    use dreaming_slp::{Interruption, Principal, TerminalReview};
    let c = Case::new(4);
    let mut m = c.integrated.clone();
    let mut rule = c.oracle();
    let d = Some(&c.delivery);
    let tr = c.changed(&c.delivery);
    let first = tr.verify(&m, d, &c.merged, &mut rule).unwrap().checks;
    let id = m.pending()[""].clone();
    m.reconcile_review(
        Principal::Reconciler,
        m.revision(),
        TerminalReview {
            mission_id: "mission%3A",
            generation: 1,
            task: None,
            reviewer: "independent",
            intent_id: &id,
            receipt_digest: &sha256(b"quota"),
            reason: Interruption::Quota,
        },
    )
    .unwrap();
    assert!(matches!(
        tr.verify(&m, d, &c.merged, &mut rule),
        Err(Error::Stale)
    ));
    assert_eq!(m.integration_rounds(), 1);
    act(
        &mut m,
        "lead",
        RequestIntegrationReview {
            reviewer: "independent".into(),
            checkout: "detached".into(),
            manifest: pin(),
            artifact: c.merged.artifact.clone(),
        },
    );
    let second = tr.verify(&m, d, &c.merged, &mut rule).unwrap();
    assert_eq!(second.outcome, Outcome::Verified);
    assert!(first.iter().all(|r| !second.checks.contains(r)));
    assert_eq!(rule.calls.len(), 6);
    assert_eq!(m.integration_rounds(), 2);
}
