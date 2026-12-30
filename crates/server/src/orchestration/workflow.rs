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

// The provider sees a readiness projection, never a dispatch permit. Keep
// apply_as, the profile pin and Git readback as the authoritative checks.
fn assign_frontier(m: &Mission) -> BTreeMap<&str, Vec<&str>> {
    if m.status() != Status::Running {
        return BTreeMap::new();
    }
    m.tasks()
        .iter()
        .filter(|(id, task)| {
            task.status == TaskStatus::Pending && !m.pending().contains_key(id.as_str())
        })
        .map(|(id, task)| {
            let awaiting = task
                .spec
                .dependencies
                .iter()
                .filter(|parent| {
                    !m.task(parent).is_some_and(|parent| {
                        parent.status == TaskStatus::Accepted && parent.artifact.is_some()
                    })
                })
                .map(String::as_str)
                .collect();
            (id.as_str(), awaiting)
        })
        .collect()
}

fn preflight_assign(m: &Mission, tasks: &[String]) -> Result<()> {
    if tasks.is_empty() || tasks.len() > 2 || (tasks.len() == 2 && tasks[0] == tasks[1]) {
        return Err(INVALID);
    }
    let frontier = assign_frontier(m);
    if tasks
        .iter()
        .any(|id| id.is_empty() || !frontier.get(id.as_str()).is_some_and(Vec::is_empty))
    {
        return Err(INVALID);
    }
    Ok(())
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

// A persisted duplicate must not release two copies of the same role turn.
// Leave all other admission, approval and observation checks authoritative.
pub(super) fn validate_independent_batch(jobs: &[Job]) -> Result<()> {
    if let [one, two] = jobs {
        if one.intent.id == two.intent.id {
            return Err(STALE);
        }
    }
    Ok(())
}

fn task_for<'a>(m: &'a Mission, job: &Job) -> Result<&'a str> {
    m.pending()
        .iter()
        .find(|(_, id)| **id == job.intent.id && job.intent.generation == m.generation())
        .map(|(k, _)| k.as_str())
        .ok_or(STALE)
}

// At work() this is called only after the existing task_for/tree/manifest
// bind has succeeded. The additional checks affect metadata alone; never
// reject a previously admitted legacy file observation.
pub(super) fn job_observation_witness(m: &Mission, job: &Job, task: &str) -> Option<ObservationWitness> {
    if job.intent.id.is_empty()
        || job.intent.generation != m.generation()
        || m.pending().get(task) != Some(&job.intent.id)
        || m.pending().values().filter(|id| **id == job.intent.id).count() != 1
        || job.intent.payload["mission_id"].as_str() != Some(m.id())
        || job.intent.payload["generation"].as_u64() != Some(m.generation())
    {
        return None;
    }
    let payload = &job.intent.payload;
    let (role, binding) = match job.intent.kind.as_str() {
        "engineer.start" | "engineer.revise"
            if !task.is_empty()
                && payload["task_id"].as_str() == Some(task)
                && payload["role"] == "engineer" =>
        {
            (Role::Engineer, payload)
        }
        "review.start" if !task.is_empty() && payload["task_id"].as_str() == Some(task) => {
            (Role::Reviewer, &payload["reviewer"])
        }
        "integration.stage" | "integration.revise" if task.is_empty() => {
            (Role::Engineer, &payload["writer"])
        }
        "integration.review" if task.is_empty() => (Role::Reviewer, &payload["reviewer"]),
        _ => return None,
    };
    if !task.is_empty() {
        let row = m.task(task)?;
        if payload["assignment_id"].as_str() != Some(row.assignment_id.as_str())
            || payload["attempt_id"].as_str() != Some(row.attempt_id.as_str())
            || (role == Role::Engineer && row.engineer() != Some(job.actor.as_str()))
        {
            return None;
        }
    }
    if job.manifest.snapshot().role != role
        || binding["actor"].as_str() != Some(job.actor.as_str())
        || binding["worktree"].as_str() != Some(job.manifest.snapshot().worktree.as_str())
        || binding["manifest"] != serde_json::to_value(job.manifest.pin()).ok()?
    {
        return None;
    }
    ObservationWitness::new(
        ObservationOrigin::Job,
        m.id(),
        &job.actor,
        role,
        m.generation(),
        m.revision(),
    )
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
        // A malformed second choice must not prepare the first task.
        preflight_assign(m, &tasks)?;
        for task in tasks {
            self.dispatch(m, plan, a, &task, Role::Engineer, false)?;
        }
        Ok(())
    }

    // Advisory projection only. Walk the Lead's already-read keys, never the
    // Engineer's resource names; an unverified seed contributes no hint.
    fn plan_writable_files<'a>(
        &self,
        m: &Mission,
        plan: &Plan,
        read: &'a BTreeMap<String, String>,
    ) -> Option<Vec<&'a str>> {
        let engineer = plan.team.get("engineer")?;
        let profile = self.profiles.mission_profile(engineer.pin()).ok()?;
        if read.len() > 24 || engineer.snapshot().effective.len() > 48
            || !Plan::exact_team_pin(engineer, Role::Engineer, &tree_id(m, "engineer"))
            || !Plan::matches_worker_profile(engineer, profile, Role::Engineer)
        {
            return None;
        }
        Some(read.keys().filter_map(|path| {
            engineer.snapshot().effective.contains(&Grant {
                capability: Capability::Write,
                resource: format!("tracked:{path}"),
            }).then_some(path.as_str())
        }).collect())
    }

    async fn lead(&self, m: &mut Mission, plan: &mut Plan) -> Result<Answer> {
        const MAX_PLAN_TASKS: usize = 32;
        const MAX_PLAN_TASK_ID_BYTES: usize = 128;
        let manifest = plan.team.get("lead").ok_or(DENIED)?.clone();
        let planning = m.status() == Status::Planning;
        let request = if planning {
            let read = files(&self.repo, &plan.base, &manifest)?;
            let mut request = json!({"operation":"plan","objective":m.objective(),"files":read,
                "instructions":"Read the supplied repository files. Design your own DAG and acceptance criteria. Return {\"type\":\"plan\",\"tasks\":[{\"id\":\"unique\",\"objective\":\"...\",\"dependencies\":[],\"criteria\":[{\"id\":\"unique\",\"oracle\":\"tracked:relative-path\",\"expected\":\"literal text that must be present after the change\"}]}],\"integration\":[same criterion schema],\"assign\":[one or two ready task IDs]}. Use only paths in files. The broker runs git grep -F and git diff --check for every criterion. Do not supply commands. Assign two independent tasks when available."});
            if let Some(paths) = self.plan_writable_files(m, plan, &read) {
                request["planningHint"] = json!({
                    "engineerWritableFiles": paths,
                    "note": "Plan edits within the listed files. Criteria may also check read-only files. This hint does not authorize edits."
                });
            }
            request
        } else {
            // Restored Missions must satisfy the same per-plan limits before
            // their task objectives enter a Lead request. Never truncate them.
            if m.tasks().len() > MAX_PLAN_TASKS
                || m.tasks().iter().any(|(id, t)| {
                    let objective = &t.spec.objective;
                    id != &t.spec.id
                        || id.len() > MAX_PLAN_TASK_ID_BYTES
                        || id.trim().is_empty()
                        || id.contains('\0')
                        || objective.len() > 4096
                        || objective.trim().is_empty()
                        || objective.contains('\0')
                })
            {
                return Err(INVALID);
            }
            let frontier = assign_frontier(m);
            let ready: Vec<_> = frontier
                .iter()
                .filter(|(_, blocked)| blocked.is_empty())
                .map(|(&id, _)| id)
                .collect();
            let current: Vec<_> = m.tasks().iter().map(|(id, t)| {
                let mut row = json!({"id":id,"objective":t.spec.objective,"status":t.status,"dependencies":t.spec.dependencies,
                    "commit":t.artifact.as_ref().map(|x|&x.commit),"lastReview":t.review_history().last()});
                if let Some(blocked) = frontier.get(id.as_str()) {
                    row["blockedBy"] = json!(blocked);
                }
                row
            }).collect();
            json!({"operation":"decide","objective":m.objective(),"tasks":current,"readyToAssign":ready,"stage":m.staged_artifact(),"integrationReview":m.integration_history().last(),
                "instructions":"Return one next decision. For an assignment, choose one or two distinct task IDs from readyToAssign and return {\"type\":\"assign\",\"tasks\":[IDs]}. Handback: {\"type\":\"request_review\",\"task\":\"id\"}. Revision required: {\"type\":\"revise\",\"task\":\"id\"}. Reviewed pass: {\"type\":\"accept\",\"task\":\"id\",\"commit\":\"exact hash\"}. When all accepted: {\"type\":\"stage\"}. Staged: {\"type\":\"request_integration_review\"}. Integration pass: {\"type\":\"complete\",\"commit\":\"exact hash\"}. Keep independent work moving if a task is blocked."})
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
                    || tasks.len() > MAX_PLAN_TASKS
                    || tasks
                        .iter()
                        .any(|t| t.id.len() > MAX_PLAN_TASK_ID_BYTES || t.criteria.len() > 12)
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

    async fn work(&self, m: &Mission, plan: &Plan, job: &Job, unique_job: bool) -> Result<Work> {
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
        let observation_scope = unique_job.then(|| job_observation_witness(m, job, task)).flatten();
        for path in bodies.keys() {
            (self.observe)(m.id(), &job.actor, "fileRead", path, observation_scope.as_ref());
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
                "instructions":if staging && revision{
                    "Revise the previously staged integration to address priorReview. Return {\"type\":\"staged\",\"edits\":{\"relative-path\":\"complete replacement text\"}} with at least one real, necessary change to an authorized writable file. Each files value is [text, writable]. Do not invent an unrelated change or return unchanged content just to satisfy this requirement. If no justified authorized change is possible, return {\"type\":\"staged\",\"edits\":{}}; the host rejects an empty integration revision, so this fails the revision rather than returning a successful stage."
                }else if staging{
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
                        return Ok(Work::Proposed(
                            Box::new(Proposal {
                                head,
                                edits,
                                patch,
                                delivery: a.delivery,
                                turn: a.turn,
                            }),
                            observation_scope,
                        ))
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
                (self.observe)(
                    m.id(), &job.actor, "fileWrite", path,
                    observation_scope.as_ref().filter(|_| manifest.snapshot().role == Role::Engineer),
                );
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
        validate_independent_batch(&plan.jobs)?;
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
                [one] => vec![self.work(&m, &plan, one, true).await?],
                [one, two] => {
                    // Always join both admitted children, including failure and cancellation.
                    // Keep the observation witness's uniqueness check as defense in depth.
                    let unique_jobs = one.intent.id != two.intent.id;
                    let (left, right) = tokio::join!(
                        self.work(&m, &plan, one, unique_jobs),
                        self.work(&m, &plan, two, unique_jobs)
                    );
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
                    Work::Proposed(p, job_scope) => {
                        let scope = job_scope.and_then(|bound| bound.from_proposal(&p.delivery, &job.manifest));
                        plan.approvals.proposals.insert(job.intent.id.clone(), *p);
                        plan.jobs.push(job.clone());
                        (self.observe)(
                            m.id(),
                            &job.actor,
                            "approval",
                            "Waiting for owner approval of an exact file patch.",
                            scope.as_ref(),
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
    Proposed(Box<Proposal>, Option<ObservationWitness>),
}

struct Finished {
    a: Answer,
    action: Action,
    proof: Proof,
    deps: Inputs,
    artifact: Artifact,
}

#[cfg(test)]
mod assignment_tests {
    use super::*;
    use std::{fs, process::Command};

    struct Repo {
        _temp: tempfile::TempDir,
        root: std::path::PathBuf,
        data: std::path::PathBuf,
        executable: std::path::PathBuf,
    }

    impl Repo {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
                .find(|path| path.is_file())
                .unwrap()
                .canonicalize()
                .unwrap();
            let dir = temp.path().canonicalize().unwrap();
            let root = dir.join("repo");
            let data = dir.join("data");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&data).unwrap();
            let repo = Self {
                _temp: temp,
                root,
                data,
                executable,
            };
            repo.git(&["init", "--template=", "-b", "main", "-q"]);
            fs::write(repo.root.join("one.txt"), "seed\n").unwrap();
            repo.git(&["add", "--", "one.txt"]);
            repo.git(&["commit", "-qm", "fixture"]);
            repo
        }

        fn git(&self, args: &[&str]) {
            let mut git = Command::new(&self.executable);
            git.current_dir(&self.root)
                .env_clear()
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(
                    "GIT_CONFIG_GLOBAL",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "core.autocrlf=false",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args);
            #[cfg(windows)]
            if let Some(root) = std::env::var_os("SystemRoot") {
                git.env("SystemRoot", root);
            }
            assert!(
                git.output().unwrap().status.success(),
                "fixture Git: {args:?}"
            );
        }

        fn repo(&self) -> Repository<'_> {
            Repository {
                executable: &self.executable,
                root: &self.root,
                data: &self.data,
            }
        }
    }

    fn profiles() -> ProfileService {
        profiles_with_files(&["one.txt"], "one.txt")
    }

    fn profiles_with_files(reads: &[&str], writable: &str) -> ProfileService {
        let mut profiles = ProfileService::default();
        for role in ["lead", "engineer", "reviewer"] {
            let mut grants: Vec<_> = reads.iter().map(|p| {
                json!({"capability":"read","resource":format!("tracked:{p}")})
            }).collect();
            if role == "engineer" {
                grants.push(json!({"capability":"write","resource":format!("tracked:{writable}")}));
            }
            profiles.apply("profile.create", json!({
                "id":role,"name":role,"profileVersion":0,"profile":{
                    "role":role,"runtime":"codex","provider_instance":"codex","model":"fixture","reasoning":null,
                    "mode":"ask","system_prompt":"Fixture role","skills":[],"grants":grants,
                    "worktree":"mission","environment":"project","supervisor_default":false
                }
            })).unwrap();
        }
        profiles
    }

    fn feasibility_reply(request: &str, writable: &str, readonly: &str) -> String {
        let q: Value = serde_json::from_str(request).unwrap();
        match q["operation"].as_str().unwrap() {
            "plan" => {
                assert_eq!(q["objective"], "fixture");
                assert_eq!(q["files"], json!({"one.txt":"seed\n","two.txt":"second\n"}));
                assert_eq!(q["planningHint"]["engineerWritableFiles"], json!([writable]));
                assert_eq!(q["planningHint"].as_object().unwrap().len(), 2);
                assert_eq!(q.as_object().unwrap().len(), 5);
                let criterion = |id: &str| json!({"id":id,"oracle":format!("tracked:{readonly}"),
                    "expected":if readonly == "one.txt" { "seed" } else { "second" }});
                json!({"type":"plan","tasks":[{"id":"t","objective":"Preserve the reference",
                    "dependencies":[],"criteria":[criterion("task-check")]}],
                    "integration":[criterion("integration-check")],"assign":["t"]})
            }
            "engineer" => {
                assert!(q.get("planningHint").is_none());
                assert_eq!(q["files"][writable][1], true);
                assert_eq!(q["files"][readonly][1], false);
                json!({"type":"submit","edits":{(readonly):"not allowed\n"}})
            }
            other => panic!("unexpected fixture operation: {other}"),
        }.to_string()
    }

    #[tokio::test]
    async fn plan_hint_tracks_pinned_engineer_writes_without_changing_read_criteria_or_edit_gate() {
        for writable in ["one.txt", "two.txt"] {
            let repo = Repo::new();
            fs::write(repo.root.join("two.txt"), "second\n").unwrap();
            repo.git(&["add", "--", "two.txt"]);
            repo.git(&["commit", "-qm", "second fixture file"]);
            let profiles = profiles_with_files(&["one.txt", "two.txt"], writable);
            let started = Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = Arc::clone(&started);
            let mut observe = Observe::silent();
            observe.event = Arc::new(move |_, actor, kind, _, _| {
                if kind == "active" {
                    seen.lock().unwrap().push(actor.to_owned());
                }
            });
            let host = Host {
                profiles: &profiles, repo: repo.repo(), cancel: Arc::new(AtomicBool::new(false)),
                runtime: NativeRuntime::from_env(), observe,
                fixture: Some(if writable == "one.txt" {
                    |q| feasibility_reply(q, "one.txt", "two.txt")
                } else {
                    |q| feasibility_reply(q, "two.txt", "one.txt")
                }),
            };
            let mut m = Mission::new("m".into(), "fixture".into(), "lead".into(), 2).unwrap();
            let plan = super::super::start(&mut m, &profiles, "lead", 1, &repo.root, &repo.data)
                .unwrap();

            // If only one key is visible never disclose the other; a swapped
            // role seed is not evidence even when its immutable profile exists.
            let visible = BTreeMap::from([("one.txt".into(), "seed\n".into())]);
            let expected: Vec<_> = (writable == "one.txt").then_some("one.txt").into_iter().collect();
            assert_eq!(host.plan_writable_files(&m, &plan, &visible), Some(expected));
            let mut wrong = plan.clone();
            wrong.team.insert("engineer".into(), plan.team["reviewer"].clone());
            assert!(host.plan_writable_files(&m, &wrong, &visible).is_none());

            let engineer = writer(&m, "t");
            let accepted = host.advance(m, plan).await.unwrap();
            assert_eq!(accepted.mission.status(), Status::Running);
            assert_eq!(accepted.plan.jobs.len(), 1);
            assert_eq!(accepted.plan.jobs[0].actor, engineer);
            assert_eq!(accepted.plan.receipts.len(), 1);
            let denied = host.advance(accepted.mission, accepted.plan).await;
            assert!(matches!(denied, Err("Edit denied. A decision cannot expand your file grants. Update the profile and start a new mission.")));
            assert_eq!(*started.lock().unwrap(), vec!["lead".to_string(), engineer]);
        }
    }

    fn fixture_batch(request: &str, second: &str) -> String {
        let request: Value = serde_json::from_str(request).unwrap();
        assert_eq!(request["operation"], "decide");
        let rows = request["tasks"].as_array().unwrap();
        let row = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(request["objective"], "fixture");
        for (id, objective) in [
            ("done", "Prepare the seed"),
            ("id-17c", " Đọc hồ sơ \"trái\" "),
            ("id-90e", "Check the right 🧭"),
            ("blocked", "Wait for the left result"),
        ] {
            assert_eq!(row(id)["objective"], objective);
            for field in ["spec", "criteria", "evidence", "files"] {
                assert!(row(id).get(field).is_none());
            }
        }
        if second == "id-90e" {
            assert_eq!(request["readyToAssign"], json!(["id-17c", "id-90e"]));
            assert_eq!(row("blocked")["status"], "pending");
            assert_eq!(row("blocked")["blockedBy"], json!(["id-17c"]));
            assert_eq!(row("id-17c")["blockedBy"], json!([]));
            assert!(row("done").get("blockedBy").is_none());
        }
        json!({"type":"assign","tasks":["id-17c",second]}).to_string()
    }

    async fn exercised_batch(valid: bool) {
        let repo = Repo::new();
        let profiles = profiles();
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut observe = Observe::silent();
        let seen = Arc::clone(&starts);
        observe.event = Arc::new(move |mission, actor, kind, _, _| {
            if kind == "active" {
                assert_eq!((mission, actor), ("m", "lead"));
                seen.fetch_add(1, Ordering::Relaxed);
            }
        });
        let host = Host {
            profiles: &profiles,
            repo: repo.repo(),
            cancel: Arc::new(AtomicBool::new(false)),
            runtime: NativeRuntime::from_env(),
            observe,
            fixture: Some(if valid {
                |q| fixture_batch(q, "id-90e")
            } else {
                |q| fixture_batch(q, "blocked")
            }),
        };
        let mut mission = Mission::new("m".into(), "fixture".into(), "lead".into(), 2).unwrap();
        let mut plan =
            super::super::start(&mut mission, &profiles, "lead", 1, &repo.root, &repo.data)
                .unwrap();
        plan.base = host.repo.head().unwrap();
        plan.jobs.clear();

        let criterion = Criterion {
            id: "pin".into(),
            oracle: "tracked:one.txt".into(),
            expected: "updated".into(),
        };
        let task = |id: &str, objective: &str, deps: &[&str]| TaskSpec {
            id: id.into(),
            objective: objective.into(),
            dependencies: deps.iter().map(|id| (*id).into()).collect(),
            criteria: vec![criterion.clone()],
        };
        // Seed a previously approved parent through the real reducer.
        let apply = |m: &mut Mission, actor: &str, a| {
            m.apply(actor, m.revision(), a).unwrap();
        };
        apply(
            &mut mission,
            "lead",
            Action::Plan {
                tasks: vec![
                    task("done", "Prepare the seed", &[]),
                    task("id-17c", " Đọc hồ sơ \"trái\" ", &["done"]),
                    task("id-90e", "Check the right 🧭", &[]),
                    task("blocked", "Wait for the left result", &["id-17c"]),
                ],
                integration: vec![criterion.clone()],
            },
        );
        let engineer = writer(&mission, "done");
        let tree_id = tree_id(&mission, &engineer);
        let artifact = if valid {
            let tree = host.repo.tree(&tree_id, &plan.base, true).unwrap();
            let commit = host
                .repo
                .edit(
                    &tree,
                    &plan.base,
                    &[("one.txt".into(), "seed\n".into())].into(),
                    &[("one.txt".into(), "updated\n".into())].into(),
                )
                .unwrap();
            Checkout {
                executable: &repo.executable,
                repository: &repo.root,
                worktree: &tree.path,
                branch: Some(&tree.branch),
                mission_id: mission.id(),
                generation: mission.generation(),
                actor: &engineer,
                intent_id: "fixture",
            }
            .capture(&plan.base, &commit)
            .unwrap()
            .artifact
        } else {
            // The model's first choice is eligible from the committed inputs,
            // but prepare would fail if Git revalidation were reached early.
            Artifact {
                commit: plan.base.clone(),
                digest: sha256(b"sentinel"),
            }
        };
        let pin = plan.team["engineer"].pin().clone();
        apply(
            &mut mission,
            "lead",
            Action::Assign {
                task: "done".into(),
                engineer: engineer.clone(),
                worktree: tree_id,
                manifest: pin.clone(),
            },
        );
        let attempt = mission.task("done").unwrap().attempt_id.clone();
        apply(
            &mut mission,
            &engineer,
            Action::Submit {
                task: "done".into(),
                attempt_id: attempt.clone(),
                artifact: artifact.clone(),
            },
        );
        apply(
            &mut mission,
            "lead",
            Action::RequestReview {
                task: "done".into(),
                reviewer: "prior-reviewer".into(),
                checkout: "prior-worktree".into(),
                manifest: pin,
                artifact: artifact.clone(),
            },
        );
        apply(
            &mut mission,
            "prior-reviewer",
            Action::Review {
                task: "done".into(),
                attempt_id: attempt,
                artifact: artifact.clone(),
                verdict: Verdict::Pass {
                    evidence: vec![Evidence {
                        criterion: criterion.id,
                        artifact: artifact.clone(),
                        receipt: sha256(b"review"),
                    }],
                },
            },
        );
        apply(
            &mut mission,
            "lead",
            Action::Accept {
                task: "done".into(),
                artifact: artifact.clone(),
            },
        );

        if valid {
            // An invalid restored input is rejected before even a fixture
            // turn. These are modeled local snapshots, not live Store writes.
            let snapshot = serde_json::to_value(&mission).unwrap();
            let mut malformed = Vec::new();
            for text in ["é".repeat(2048) + "!", "  ".into(), "x\0y".into()] {
                let mut bad = snapshot.clone();
                bad["tasks"]["id-17c"]["spec"]["objective"] = json!(text);
                malformed.push(bad);
            }
            let mut mismatch = snapshot.clone();
            mismatch["tasks"]["id-17c"]["spec"]["id"] = json!("id-90e");
            malformed.push(mismatch);
            // A corrupt persisted map can have matching key/spec IDs, yet
            // still violate native Plan ID bounds. Do not send its objective.
            for id in [String::new(), " \t".into(), "x\0y".into(), "é".repeat(64) + "x"] {
                let mut bad = snapshot.clone();
                let tasks = bad["tasks"].as_object_mut().unwrap();
                let mut task = tasks.remove("id-90e").unwrap();
                task["spec"]["id"] = json!(&id);
                assert!(tasks.insert(id, task).is_none());
                malformed.push(bad);
            }
            let mut too_many = snapshot.clone();
            let template = &snapshot["tasks"]["id-90e"];
            for i in 0..29 {
                let id = format!("extra-{i}");
                let mut task = template.clone();
                task["spec"]["id"] = json!(&id);
                too_many["tasks"].as_object_mut().unwrap().insert(id, task);
            }
            malformed.push(too_many);
            for bad in malformed {
                let m: Mission = serde_json::from_value(bad).unwrap();
                assert!(matches!(host.advance(m, plan.clone()).await, Err(e) if e == INVALID));
            }
            assert_eq!(starts.load(Ordering::Relaxed), 0);
        }

        if valid {
            let outcome = host.advance(mission, plan).await.unwrap();
            assert_eq!(
                outcome.mission.task("id-17c").unwrap().status,
                TaskStatus::Running
            );
            assert_eq!(
                outcome.mission.task("id-90e").unwrap().status,
                TaskStatus::Running
            );
            assert_eq!(
                outcome.mission.task("blocked").unwrap().status,
                TaskStatus::Pending
            );
            assert_eq!(outcome.plan.jobs.len(), 2);
        } else {
            assert_eq!(host.verify(&mission, &plan, "done", &artifact), Err(GIT));
            match host.advance(mission, plan).await {
                Err(reason) => assert_eq!(
                    reason, INVALID,
                    "prepared first task before preflighting batch"
                ),
                Ok(_) => panic!("invalid second assignment reached the dispatch path"),
            }
        }
        assert_eq!(starts.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn lead_rejects_invalid_second_choice_before_preparing_first() {
        exercised_batch(false).await;
    }

    #[tokio::test]
    async fn lead_dispatches_two_eligible_choices_from_the_actual_frontier() {
        exercised_batch(true).await;
    }

    fn integration_fixture(request: &str, correction: bool) -> String {
        let q:Value=serde_json::from_str(request).unwrap();
        match q["operation"].as_str().unwrap() {
            "plan"=>json!({"type":"plan","tasks":[{"id":"one","objective":"Update the file","dependencies":[],
                "criteria":[{"id":"task-check","oracle":"tracked:one.txt","expected":"updated"}]}],
                "integration":[{"id":"integration-check","oracle":"tracked:one.txt","expected":"updated"}],
                "assign":["one"]}),
            "decide"=>{
                if !q["stage"].is_null() {
                    json!({"type":"request_integration_review"})
                } else {
                    let t=&q["tasks"][0];
                    match t["status"].as_str().unwrap() {
                        "handback"=>json!({"type":"request_review","task":"one"}),
                        "reviewed"=>json!({"type":"accept","task":"one","commit":t["commit"]}),
                        "accepted"=>json!({"type":"stage"}),
                        other=>panic!("unexpected fixture decision: {other}"),
                    }
                }
            }
            "engineer"=>{
                assert_eq!(q["instructions"].as_str().unwrap(),
                    r#"Implement the objective and address any prior finding. Return {"type":"submit","edits":{"relative-path":"complete replacement text"}}. Each files value is [text, writable]. Edit only authorized files. The host commits the result on your task branch."#);
                assert_eq!(q["files"]["one.txt"][1],true);
                json!({"type":"submit","edits":{"one.txt":"updated\n"}})
            }
            "review"=>{
                assert_eq!(q["allChecksPassed"],true);
                if q["task"]=="" {
                    // A legitimate semantic correction beyond the literal
                    // criterion, as the existing reviewer contract allows.
                    json!({"type":"request_changes","commit":q["commit"],"finding":"Clarify the updated text."})
                } else {
                    json!({"type":"pass","commit":q["commit"]})
                }
            }
            "stage"=>{
                let text=q["instructions"].as_str().unwrap();
                assert_eq!(q["files"]["one.txt"][1],true);
                if q["priorReview"].is_null() {
                    assert_eq!(text,r#"Inspect the broker's integration of the accepted commits. Return {"type":"staged","edits":{}} if correct, or supply complete replacement file contents in edits to repair the integrated result. Each files value is [text, writable]."#);
                    json!({"type":"staged","edits":{}})
                } else {
                    assert_eq!(q["priorReview"]["decision"]["finding"],"Clarify the updated text.");
                    assert!(text.contains("at least one real, necessary change to an authorized writable file"));
                    assert!(text.contains("Do not invent an unrelated change or return unchanged content"));
                    assert!(text.contains("If no justified authorized change is possible"));
                    assert!(text.contains(r#"{"type":"staged","edits":{"relative-path":"complete replacement text"}}"#));
                    assert!(text.contains(r#"{"type":"staged","edits":{}}; the host rejects an empty integration revision"#));
                    assert!(text.contains("rather than returning a successful stage"));
                    assert!(!text.contains("if correct"));
                    if correction {
                        json!({"type":"staged","edits":{"one.txt":"updated and clarified\n"}})
                    } else {
                        // This is explicitly the existing rejected outcome,
                        // not a permitted no-change answer to a revision.
                        json!({"type":"staged","edits":{}})
                    }
                }
            }
            other=>panic!("unexpected fixture operation: {other}"),
        }.to_string()
    }

    async fn exercise_integration_revision(correction: bool) {
        // The actual Host::advance and Work path, with only provider replies
        // substituted; repo, pinned grants, reducer and candidate checks are
        // the existing disposable fixture implementation.
        let repo=Repo::new();
        let profiles=profiles();
        let host=Host {
            profiles:&profiles, repo:repo.repo(),
            cancel:Arc::new(AtomicBool::new(false)),
            runtime:NativeRuntime::from_env(), observe:Observe::silent(),
            fixture:Some(if correction {
                |q|integration_fixture(q,true)
            } else {
                |q|integration_fixture(q,false)
            }),
        };
        let mut m=Mission::new("m".into(),"fixture".into(),"lead".into(),2).unwrap();
        let mut plan=super::super::start(&mut m,&profiles,"lead",1,&repo.root,&repo.data).unwrap();
        let mut initially_staged=None;
        for _ in 0..12 {
            let outcome=host.advance(m,plan).await.unwrap();
            m=outcome.mission;
            plan=outcome.plan;
            assert!(plan.jobs.len()<=2);
            if let Some(stage)=m.staged_artifact() {
                initially_staged=Some(stage.clone());
            }
            if plan.jobs.first().is_some_and(|j|j.intent.kind=="integration.revise") {
                assert_eq!(plan.jobs.len(),1);
                assert!(m.staged_artifact().is_none());
                let old=initially_staged.expect("initial integration did not accept empty edits");
                assert_eq!(plan.stage.as_ref(),Some(&old));
                host.verify(&m,&plan,"",&old).unwrap();
                if correction {
                    let corrected=host.advance(m,plan).await.unwrap();
                    let staged=corrected.mission.staged_artifact().unwrap();
                    assert_ne!(*staged,old);
                    assert_eq!(corrected.plan.stage.as_ref(),Some(staged));
                    assert!(corrected.plan.jobs.len()<=2);
                } else {
                    let previous_m=m.clone();
                    let previous_plan=plan.clone();
                    assert!(matches!(host.advance(m,plan).await,Err(INVALID)));
                    // The unchanged parser refused the empty revision before
                    // any edit, leaving the prior exact writer checkout.
                    host.verify(&previous_m,&previous_plan,"",&old).unwrap();
                }
                return;
            }
            assert!(!outcome.done);
        }
        panic!("fixture did not reach integration.revise");
    }

    #[tokio::test]
    async fn integration_revision_prompt_matches_real_empty_and_nonempty_edit_gate() {
        exercise_integration_revision(false).await;
        exercise_integration_revision(true).await;
    }

}
