use super::approval::Proposal;
use super::transport::Answer;
use super::*;
use dreaming_slp::{TaskSpec, MAX_REVIEW_ROUNDS};

type Inputs = BTreeMap<String, Artifact>;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Lead {
    Plan {
        tasks: Vec<TaskSpec>,
        integration: Vec<Criterion>,
        assign: Vec<String>,
    },
    Assign {
        tasks: Vec<String>,
    },
    RequestReview {
        task: String,
    },
    Revise {
        task: String,
    },
    Accept {
        task: String,
        commit: String,
    },
    Stage,
    RequestIntegrationReview,
    Complete {
        commit: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Submit { edits: BTreeMap<String, String> },
    Staged { edits: BTreeMap<String, String> },
    Pass { commit: String },
    RequestChanges { commit: String, finding: String },
}

#[derive(Default)]
struct Proof {
    checks: Vec<Evidence>,
    rerun: InputChecks,
}

impl Proof {
    fn observation<'a>(&'a self, artifact: &'a Artifact, inputs: &'a Inputs) -> Observation<'a> {
        Observation::Candidate {
            artifact,
            inputs,
            checks: &self.checks,
            input_checks: &self.rerun,
        }
    }
}

fn subject(m: &Mission, task: &str) -> Result<Artifact> {
    if task.is_empty() {
        m.staged_artifact()
    } else {
        m.task(task).and_then(|t| t.artifact.as_ref())
    }
    .cloned()
    .ok_or(STALE)
}

fn inputs(m: &Mission, task: &str) -> Result<Inputs> {
    let ids: Vec<_> = if task.is_empty() {
        m.tasks().keys().collect()
    } else {
        m.task(task)
            .ok_or(STALE)?
            .spec
            .dependencies
            .iter()
            .collect()
    };
    ids.into_iter()
        .map(|key| {
            let t = m
                .task(key)
                .filter(|t| t.status == TaskStatus::Accepted)
                .ok_or(STALE)?;
            Ok((key.clone(), t.artifact.clone().ok_or(STALE)?))
        })
        .collect()
}

fn writer(m: &Mission, task: &str) -> String {
    if task.is_empty() {
        format!("writer:{}", m.id())
    } else {
        format!(
            "engineer:{}",
            sha256(format!("{}\0{task}", m.id()).as_bytes())
        )
    }
}

fn task_for<'a>(m: &'a Mission, job: &Job) -> Result<&'a str> {
    m.pending()
        .iter()
        .find(|(_, id)| **id == job.intent.id && job.intent.generation == m.generation())
        .map(|(k, _)| k.as_str())
        .ok_or(STALE)
}

impl Host<'_> {
    fn observe(
        &self,
        m: &Mission,
        plan: &Plan,
        task: &str,
        artifact: &Artifact,
        tree: &Tree,
        actor: &str,
    ) -> Result<()> {
        let checkout = Checkout {
            executable: self.repo.executable,
            repository: self.repo.root,
            worktree: &tree.path,
            branch: Some(&tree.branch),
            mission_id: m.id(),
            generation: m.generation(),
            actor,
            intent_id: &format!("{}-{}", m.id(), m.revision()),
        };
        let dependencies = inputs(m, task)?;
        let read = if dependencies.is_empty() {
            checkout.capture(&plan.base, &artifact.commit)
        } else {
            let accepted = dependencies
                .iter()
                .map(|(id, a)| {
                    (
                        id.clone(),
                        Accepted {
                            base_commit: &plan.base,
                            artifact: a,
                        },
                    )
                })
                .collect();
            checkout.staging(&plan.base, &artifact.commit, &accepted)
        }
        .map_err(|_| GIT)?;
        if read.artifact != *artifact || (!task.is_empty() && read.patch().is_empty()) {
            return Err(STALE);
        }
        Ok(())
    }

    fn verify(&self, m: &Mission, plan: &Plan, task: &str, artifact: &Artifact) -> Result<()> {
        let actor = writer(m, task);
        let tree = self
            .repo
            .tree(&tree_id(m, &actor), &artifact.commit, false)
            .map_err(|_| GIT)?;
        self.observe(m, plan, task, artifact, &tree, &actor)
    }

    fn checks(
        &self,
        m: &Mission,
        plan: &Plan,
        task: &str,
        artifact: &Artifact,
        manifest: &Manifest,
    ) -> Result<Proof> {
        let bodies = files(&self.repo, &artifact.commit, manifest)?;
        let run = |criteria: &[Criterion]| -> Result<Vec<_>> {
            criteria
                .iter()
                .map(|c| {
                    self.repo
                        .check(&plan.base, artifact, c, &bodies)
                        .map_err(|_| "Pinned Git criteria failed on the candidate.")
                })
                .collect()
        };
        let mut rerun = InputChecks::new();
        let checks = if task.is_empty() {
            for (id, t) in m.tasks() {
                rerun.insert(id.clone(), run(&t.spec.criteria)?);
            }
            run(m.integration_criteria())?
        } else {
            run(&m.task(task).ok_or(STALE)?.spec.criteria)?
        };
        Ok(Proof { checks, rerun })
    }

    fn bind(&self, m: &Mission, plan: &Plan, actor: &str, role: Role) -> Result<Manifest> {
        let seed = plan.team.get(role_key(role)).ok_or(DENIED)?;
        let p = self
            .profiles
            .mission_profile(seed.pin())
            .map_err(|_| DENIED)?;
        let host = context(p, &tree_id(m, actor), self.repo.data)?;
        self.profiles
            .resolve_role_tree(seed, &host)
            .map_err(|_| DENIED)
    }

    fn dispatch(
        &self,
        m: &mut Mission,
        plan: &mut Plan,
        answer: &Answer,
        task: &str,
        role: Role,
        revise: bool,
    ) -> Result<()> {
        let review = role == Role::Reviewer;
        let actor = if review {
            format!("reviewer:{}:{}", m.id(), m.revision())
        } else {
            writer(m, task)
        };
        let manifest = self.bind(m, plan, &actor, role)?;
        let tree = manifest.snapshot().worktree.clone();
        let pin = manifest.pin().clone();
        let deps = inputs(m, task)?;
        for (id, artifact) in &deps {
            self.verify(m, plan, id, artifact)?;
        }
        let candidate = if review || revise {
            let artifact = subject(m, task)?;
            self.verify(m, plan, task, &artifact)?;
            Some(artifact)
        } else {
            None
        };
        let action = match (review, task.is_empty(), revise) {
            (true, true, _) => Action::RequestIntegrationReview {
                reviewer: actor.clone(),
                checkout: tree,
                manifest: pin,
                artifact: candidate.clone().ok_or(STALE)?,
            },
            (true, false, _) => Action::RequestReview {
                task: task.into(),
                reviewer: actor.clone(),
                checkout: tree,
                manifest: pin,
                artifact: candidate.clone().ok_or(STALE)?,
            },
            (false, true, false) => Action::Stage {
                writer: actor.clone(),
                worktree: tree,
                manifest: pin,
            },
            (false, false, true) => Action::Revise { task: task.into() },
            (false, false, false) => Action::Assign {
                task: task.into(),
                engineer: actor.clone(),
                worktree: tree,
                manifest: pin,
            },
            _ => return Err(STALE),
        };
        let observation = Observation::Dispatch {
            actor: &actor,
            manifest: &manifest,
            inputs: &deps,
            candidate: candidate.as_ref(),
        };
        let intent = answer
            .apply(m, action, None, observation)?
            .pop()
            .ok_or(STALE)?;
        plan.jobs.push(Job {
            intent,
            actor,
            manifest,
        });
        Ok(())
    }

    fn assign(
        &self,
        m: &mut Mission,
        plan: &mut Plan,
        a: &Answer,
        tasks: Vec<String>,
    ) -> Result<()> {
        if tasks.is_empty() || tasks.len() > 2 {
            return Err(INVALID);
        }
        for task in tasks {
            if task.is_empty() {
                return Err(INVALID);
            }
            self.dispatch(m, plan, a, &task, Role::Engineer, false)?;
        }
        Ok(())
    }

    async fn lead(&self, m: &mut Mission, plan: &mut Plan) -> Result<Answer> {
        let manifest = plan.team.get("lead").ok_or(DENIED)?.clone();
        let planning = m.status() == Status::Planning;
        let mut current = vec![];
        for (id, t) in m.tasks() {
            current.push(json!({"id":id,"status":t.status,"dependencies":t.spec.dependencies,
                "commit":t.artifact.as_ref().map(|x|&x.commit),"lastReview":t.review_history().last()}));
        }
        let request = if planning {
            let read = files(&self.repo, &plan.base, &manifest)?;
            json!({"operation":"plan","objective":m.objective(),"files":read,
                "instructions":"Read the supplied repository files. Design your own DAG and acceptance criteria. Return {\"type\":\"plan\",\"tasks\":[{\"id\":\"unique\",\"objective\":\"...\",\"dependencies\":[],\"criteria\":[{\"id\":\"unique\",\"oracle\":\"tracked:relative-path\",\"expected\":\"literal text that must be present after the change\"}]}],\"integration\":[same criterion schema],\"assign\":[one or two ready task IDs]}. Use only paths in files. The broker runs git grep -F and git diff --check for every criterion. Do not supply commands. Assign two independent tasks when available."})
        } else {
            json!({"operation":"decide","objective":m.objective(),"tasks":current,"stage":m.staged_artifact(),"integrationReview":m.integration_history().last(),
                "instructions":"Return one next decision. Ready pending tasks: {\"type\":\"assign\",\"tasks\":[one or two task IDs]}. Handback: {\"type\":\"request_review\",\"task\":\"id\"}. Revision required: {\"type\":\"revise\",\"task\":\"id\"}. Reviewed pass: {\"type\":\"accept\",\"task\":\"id\",\"commit\":\"exact hash\"}. When all accepted: {\"type\":\"stage\"}. Staged: {\"type\":\"request_integration_review\"}. Integration pass: {\"type\":\"complete\",\"commit\":\"exact hash\"}. Keep independent work moving if a task is blocked."})
        };
        let a = self.ask(m, m.lead(), &manifest, request).await?;
        let next: Lead = serde_json::from_str(&a.text).map_err(|_| INVALID)?;
        self.live()?;
        match next {
            Lead::Plan {
                tasks,
                integration,
                assign,
            } if planning => {
                let job = plan.jobs.pop().ok_or(STALE)?;
                if job.actor != m.lead()
                    || !task_for(m, &job)?.is_empty()
                    || tasks.len() > 32
                    || tasks
                        .iter()
                        .any(|t| t.id.len() > 128 || t.criteria.len() > 12)
                    || integration.len() > 12
                {
                    return Err(INVALID);
                }
                let files = files(&self.repo, &plan.base, &manifest)?;
                for c in integration
                    .iter()
                    .chain(tasks.iter().flat_map(|t| &t.criteria))
                {
                    let path =
                        dreaming_slp::checkout::mission::tracked(&c.oracle).ok_or(INVALID)?;
                    if !files.contains_key(path)
                        || c.expected.contains(['\r', '\n'])
                        || c.expected.len() > 1024
                    {
                        return Err(INVALID);
                    }
                }
                a.apply(
                    m,
                    Action::Plan { tasks, integration },
                    Some(&job.intent.id),
                    Observation::None,
                )?;
                self.assign(m, plan, &a, assign)?;
            }
            Lead::Assign { tasks } if !planning => self.assign(m, plan, &a, tasks)?,
            Lead::RequestReview { task } if !task.is_empty() => {
                self.dispatch(m, plan, &a, &task, Role::Reviewer, false)?
            }
            Lead::Revise { task } if !task.is_empty() => {
                self.dispatch(m, plan, &a, &task, Role::Engineer, true)?
            }
            Lead::Stage => self.dispatch(m, plan, &a, "", Role::Engineer, false)?,
            Lead::RequestIntegrationReview => {
                self.dispatch(m, plan, &a, "", Role::Reviewer, false)?
            }
            Lead::Accept { task, commit } if !task.is_empty() => {
                self.accept(m, plan, &a, &task, &commit)?
            }
            Lead::Complete { commit } => self.accept(m, plan, &a, "", &commit)?,
            _ => return Err(INVALID),
        }
        Ok(a)
    }

    fn accept(
        &self,
        m: &mut Mission,
        plan: &Plan,
        a: &Answer,
        task: &str,
        commit: &str,
    ) -> Result<()> {
        let artifact = subject(m, task)?;
        if artifact.commit != commit {
            return Err(STALE);
        }
        let deps = inputs(m, task)?;
        for (id, pin) in &deps {
            self.verify(m, plan, id, pin)?;
        }
        self.verify(m, plan, task, &artifact)?;
        let proof = self.checks(
            m,
            plan,
            task,
            &artifact,
            plan.team.get("reviewer").ok_or(DENIED)?,
        )?;
        let action = if task.is_empty() {
            Action::Complete {
                artifact: artifact.clone(),
            }
        } else {
            Action::Accept {
                task: task.into(),
                artifact: artifact.clone(),
            }
        };
        a.apply(m, action, None, proof.observation(&artifact, &deps))?;
        Ok(())
    }

    async fn work(&self, m: &Mission, plan: &Plan, job: &Job) -> Result<Work> {
        self.live()?;
        let task = task_for(m, job)?;
        let staging = task.is_empty();
        let review = job.manifest.snapshot().role == Role::Reviewer;
        let revision = matches!(
            job.intent.kind.as_str(),
            "engineer.revise" | "integration.revise"
        );
        let deps = inputs(m, task)?;
        for (id, a) in &deps {
            self.verify(m, plan, id, a)?;
        }
        let previous = if review {
            Some(subject(m, task)?)
        } else if revision {
            if staging {
                plan.stage.clone()
            } else {
                let last = m
                    .task(task)
                    .and_then(|t| t.review_history().pop())
                    .ok_or(STALE)?;
                Some(Artifact {
                    commit: last.commit.into(),
                    digest: last.digest.into(),
                })
            }
        } else {
            None
        };
        if (review || revision) && previous.is_none() {
            return Err(STALE);
        }
        if let Some(pin) = &previous {
            self.verify(m, plan, task, pin)?;
        }
        let expected = previous.as_ref().map_or(plan.base.as_str(), |a| &a.commit);
        let manifest = &job.manifest;
        let tree_id = tree_id(m, &job.actor);
        if tree_id != manifest.snapshot().worktree
            || self.bind(m, plan, &job.actor, manifest.snapshot().role)? != *manifest
        {
            return Err(DENIED);
        }
        self.live()?;
        let proposal = plan.approvals.proposals.get(&job.intent.id);
        let expected = proposal.map_or(expected, |p| p.head.as_str());
        let tree = self
            .repo
            .tree(&tree_id, expected, !revision && proposal.is_none())
            .map_err(|_| GIT)?;
        let head = if !review && !revision && !deps.is_empty() && proposal.is_none() {
            self.live()?;
            self.repo
                .merge(
                    &tree,
                    &deps.values().map(|a| a.commit.clone()).collect::<Vec<_>>(),
                )
                .map_err(|_| GIT)?
        } else {
            expected.to_owned()
        };
        let bodies = files(&self.repo, &head, manifest)?;
        for path in bodies.keys() {
            (self.observe)(m.id(), &job.actor, "fileRead", path);
        }
        let criteria = if staging {
            m.integration_criteria()
        } else {
            &m.task(task).ok_or(STALE)?.spec.criteria
        };
        let attempt = if staging {
            String::new()
        } else {
            m.task(task).ok_or(STALE)?.attempt_id.clone()
        };
        let scope = if staging {
            m.objective()
        } else {
            &m.task(task).ok_or(STALE)?.spec.objective
        };
        if review {
            let pin = previous.as_ref().ok_or(STALE)?;
            self.observe(m, plan, task, pin, &tree, &job.actor)?;
            let checked = self.checks(m, plan, task, pin, manifest);
            let q = json!({"operation":"review","task":task,"objective":scope,"files":bodies,"baseFiles":files(&self.repo,&plan.base,manifest)?,
                "criteria":criteria,"inputCriteria":if staging {m.tasks().iter().map(|(k,t)|(k,&t.spec.criteria)).collect::<BTreeMap<_,_>>()} else {BTreeMap::new()},
                "commit":head,"allChecksPassed":checked.is_ok(),
                "instructions":"Independently evaluate the exact candidate and all requirements. The broker ran git diff --check and git grep -F for each expected literal. Return {\"type\":\"pass\",\"commit\":\"exact hash\"} only if satisfied and checks passed. Otherwise return {\"type\":\"request_changes\",\"commit\":\"exact hash\",\"finding\":\"specific actionable defect\"}."});
            let a = self.ask(m, &job.actor, manifest, q).await?;
            let reply: Reply = serde_json::from_str(&a.text).map_err(|_| INVALID)?;
            self.observe(m, plan, task, pin, &tree, &job.actor)?;
            self.verify(m, plan, task, pin)?;
            let (proof, verdict) = match reply {
                Reply::Pass { commit } if commit == head => {
                    let proof = checked?;
                    let verdict = Verdict::Pass {
                        evidence: proof.checks.clone(),
                    };
                    (proof, verdict)
                }
                Reply::RequestChanges { commit, finding } if commit == head => {
                    (Proof::default(), Verdict::RequestChanges { finding })
                }
                _ => return Err(INVALID),
            };
            let action = if staging {
                Action::ReviewIntegration {
                    artifact: pin.clone(),
                    verdict,
                }
            } else {
                Action::Review {
                    task: task.into(),
                    attempt_id: attempt,
                    artifact: pin.clone(),
                    verdict,
                }
            };
            Ok(Work::Finished(Box::new(Finished {
                a,
                action,
                proof,
                deps,
                artifact: pin.clone(),
            })))
        } else {
            let writable: BTreeMap<_, _> = bodies
                .into_iter()
                .map(|(path, body)| {
                    let allowed = manifest.snapshot().effective.contains(&Grant {
                        capability: Capability::Write,
                        resource: format!("tracked:{path}"),
                    });
                    (path, (body, allowed))
                })
                .collect();
            let (a, edits) = if let Some(saved) = proposal {
                (self.restore(m, job, saved)?, saved.edits.clone())
            } else {
                let q = json!({"operation":if staging{"stage"}else{"engineer"},"task":task,"objective":scope,"files":writable,
                "commit":head,"criteria":criteria,"priorReview":job.intent.payload["prior_review"],"inputs":deps,
                "instructions":if staging{
                    "Inspect the broker's integration of the accepted commits. Return {\"type\":\"staged\",\"edits\":{}} if correct, or supply complete replacement file contents in edits to repair the integrated result. Each files value is [text, writable]."
                }else{
                    "Implement the objective and address any prior finding. Return {\"type\":\"submit\",\"edits\":{\"relative-path\":\"complete replacement text\"}}. Each files value is [text, writable]. Edit only authorized files. The host commits the result on your task branch."
                }});
                let a = self.ask(m, &job.actor, manifest, q).await?;
                let reply: Reply = serde_json::from_str(&a.text).map_err(|_| INVALID)?;
                let edits = match reply {
                    Reply::Submit { edits } if !staging && !edits.is_empty() => edits,
                    Reply::Staged { edits } if staging && (!revision || !edits.is_empty()) => edits,
                    _ => return Err(INVALID),
                };
                (a, edits)
            };
            let allowed = writable
                .into_iter()
                .filter_map(|(k, (v, ok))| ok.then_some((k, v)))
                .collect::<BTreeMap<_, _>>();
            if edits.keys().any(|path| !allowed.contains_key(path)) {
                return Err("Edit denied. A decision cannot expand your file grants. Update the profile and start a new mission.");
            }
            if manifest.snapshot().mode == Mode::Supervised && !edits.is_empty() {
                let patch = Repository::patch(&allowed, &edits).map_err(|_| DENIED)?;
                match proposal {
                    Some(saved) if saved.patch == patch && saved.head == head => {}
                    Some(_) => return Err(STALE),
                    None => {
                        return Ok(Work::Proposed(Box::new(Proposal {
                            head,
                            edits,
                            patch,
                            delivery: a.delivery,
                            turn: a.turn,
                        })))
                    }
                }
            }
            self.live()?;
            let commit = if edits.is_empty() {
                head
            } else {
                self.repo
                    .edit(&tree, &head, &allowed, &edits)
                    .map_err(|_| GIT)?
            };
            for path in edits.keys() {
                (self.observe)(m.id(), &job.actor, "fileWrite", path);
            }
            let read = Checkout {
                executable: self.repo.executable,
                repository: self.repo.root,
                worktree: &tree.path,
                branch: Some(&tree.branch),
                mission_id: m.id(),
                generation: m.generation(),
                actor: &job.actor,
                intent_id: &job.intent.id,
            }
            .capture(&plan.base, &commit)
            .map_err(|_| GIT)?;
            let artifact = read.artifact;
            self.observe(m, plan, task, &artifact, &tree, &job.actor)?;
            let action = if staging {
                Action::Staged {
                    artifact: artifact.clone(),
                    inputs: deps.clone(),
                }
            } else {
                Action::Submit {
                    task: task.into(),
                    attempt_id: attempt,
                    artifact: artifact.clone(),
                }
            };
            Ok(Work::Finished(Box::new(Finished {
                a,
                action,
                proof: Proof::default(),
                deps,
                artifact,
            })))
        }
    }

    pub(super) async fn advance(&self, mut m: Mission, mut plan: Plan) -> Result<Outcome> {
        self.live()?;
        if !plan.current(self.profiles)
            || !matches!(
                m.status(),
                Status::Planning | Status::Running | Status::Integrating
            )
        {
            return Err(STALE);
        }
        let head = self.repo.head().map_err(|_| GIT)?;
        if plan.base.is_empty() {
            plan.base = head;
        }
        let count = plan.receipts.len();
        if m.status() == Status::Planning || plan.jobs.is_empty() {
            let a = self.lead(&mut m, &mut plan).await?;
            plan.receipts.push((a.turn, a.delivery));
        } else {
            plan.require_approval(&m)?;
            let jobs = std::mem::take(&mut plan.jobs);
            let results = match jobs.as_slice() {
                [one] => vec![self.work(&m, &plan, one).await?],
                [one, two] => {
                    // Always join both children, including failure and cancellation.
                    let (left, right) =
                        tokio::join!(self.work(&m, &plan, one), self.work(&m, &plan, two));
                    if matches!(left, Err(UNCERTAIN)) || matches!(right, Err(UNCERTAIN)) {
                        return Err(UNCERTAIN);
                    }
                    vec![left?, right?]
                }
                _ => return Err(STALE),
            };
            plan.approvals.proposals.clear();
            for (job, result) in jobs.iter().zip(results) {
                let result = match result {
                    Work::Proposed(p) => {
                        plan.approvals.proposals.insert(job.intent.id.clone(), *p);
                        plan.jobs.push(job.clone());
                        (self.observe)(
                            m.id(),
                            &job.actor,
                            "approval",
                            "Waiting for owner approval of an exact file patch.",
                        );
                        continue;
                    }
                    Work::Finished(result) => *result,
                };
                self.live()?;
                let Finished {
                    a,
                    action,
                    artifact,
                    proof,
                    deps,
                } = result;
                if matches!(action, Action::Staged { .. }) {
                    plan.stage = Some(artifact.clone());
                }
                let intents = a.apply(
                    &mut m,
                    action,
                    Some(&job.intent.id),
                    proof.observation(&artifact, &deps),
                )?;
                for intent in intents {
                    if intent.kind != "integration.revise" {
                        return Err(STALE);
                    }
                    let actor = writer(&m, "");
                    let manifest = self.bind(&m, &plan, &actor, Role::Engineer)?;
                    plan.jobs.push(Job {
                        intent,
                        actor,
                        manifest,
                    });
                }
                plan.receipts.push((a.turn, a.delivery));
            }
        }
        self.live()?;
        let waiting = plan.suspend(&mut m)?;
        let receipt = sha256(
            &serde_json::to_vec(&(&plan.receipts[count..], plan.approval(&m).map(|a| a.id)))
                .map_err(|_| STALE)?,
        );
        let blocked = m.integration_blocked()
            || m.tasks().values().any(|t| {
                t.status == TaskStatus::Blocked && t.review_rounds() >= MAX_REVIEW_ROUNDS as usize
            }) && !m.tasks().values().any(|t| match t.status {
                TaskStatus::Pending => t
                    .spec
                    .dependencies
                    .iter()
                    .all(|id| m.task(id).is_some_and(|d| d.status == TaskStatus::Accepted)),
                TaskStatus::Accepted | TaskStatus::Blocked => false,
                _ => true,
            });
        let done = m.status() == Status::Completed || blocked;
        plan.phase = if waiting {
            "awaiting_approval".into()
        } else if blocked {
            "blocked.review_limit".into()
        } else if done {
            "completed".into()
        } else {
            plan.jobs
                .first()
                .map_or("lead.decide", |j| j.intent.kind.as_str())
                .into()
        };
        Ok(Outcome {
            mission: m,
            plan,
            done,
            receipt,
        })
    }
}

enum Work {
    Finished(Box<Finished>),
    Proposed(Box<Proposal>),
}

struct Finished {
    a: Answer,
    action: Action,
    proof: Proof,
    deps: Inputs,
    artifact: Artifact,
}
