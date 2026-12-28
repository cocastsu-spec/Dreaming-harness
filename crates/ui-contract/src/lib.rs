//! The public projection is not the persisted domain model. Never return
//! provider credentials, raw tool data, or ungranted conversations here.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod agent_enrollment;
pub mod agent_memory;
pub mod appearance;
pub mod fork_draft;
pub mod project_notes;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub project_id: String,
    pub project_path: String,
    pub revision: u64,
    /// Presentation only, issued by the authenticated external native host.
    /// Old and paired-browser workspaces omit this marker entirely.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub project_notes_v1: bool,
    /// Independent private external owner enrollment presentation, not grant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_enrollment_v1: bool,
    /// Explicit private external owner memory management presentation only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_memory_v1: bool,
    /// Presentation of the existing native Start budget v1 option.
    /// Absent on older hosts or when no existing native Lead is eligible.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mission_budget_v1: bool,
    /// The existing private Desktop-only Mission page readback is available
    /// for presentation. This marker is never an authorization or command.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mission_page_v1: bool,
    pub profiles: Vec<ProfileRow>,
    pub missions: Vec<MissionRow>,
    /// Actions available for presentation. The server rechecks every request.
    pub capabilities: Vec<String>,
    pub router: Option<Value>,
    pub supervisor: Option<Value>,
    pub notice: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRow {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub permission_mode: String,
    /// Compatible with direct workspace chat. Never grants access on its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat_writable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eligibility: Option<Eligibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight: Option<PreflightRow>,
}

/// Owner-requested diagnostics for a specific saved Lead. These values are
/// historical observations, never an authorization, launch, or delivery.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PreflightRow {
    pub profile_id: String,
    pub profile_version: u64,
    pub checked_revision: u64,
    pub decision: String,
    pub scope: String,
    pub transport: String,
    pub manifest_digest: Option<String>,
    pub effective_grants: Option<usize>,
    pub loaded_skills: Option<usize>,
}

/// Read-only eligibility for the Start action, not a provider or tool grant.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Eligibility {
    pub can_start: bool,
    pub reason: String,
    pub runtime: String,
    pub requested_grants: usize,
    pub requested_skills: usize,
}

/// The optional requested-reasoning wire value has two verified states.
/// An absent or legacy null field is unrecorded, never an implied default.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", content = "effort", rename_all = "camelCase")]
pub enum RequestedReasoning {
    Unset,
    Selected(String),
}

/// The exact saved Lead revision. Never substitute current profile data.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunProfileView {
    pub profile_id: String,
    pub profile_version: u64,
    pub manifest_digest: String,
    pub runtime: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_reasoning: Option<RequestedReasoning>,
    pub permission_mode: String,
    pub current: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MissionApproval {
    pub id: String,
    pub summary: String,
}

/// Optional already-declared TASK review setup subject, tied to the same
/// reported approval. Display only; not checkout evidence or a decision.
/// The original MissionApproval envelope and identity stay separate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskReviewSetupTarget {
    pub base_commit: String,
    pub candidate_commit: String,
    pub candidate_digest: String,
}

/// Saved owner policy, not current remaining allowance, a spend meter, or
/// a permission to dispatch. Old hosts may omit this projection entirely.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum MissionBudgetReadback {
    NoOptionalBudget {},
    Configured { limits: MissionBudgetPolicy },
    Unavailable {},
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionBudgetPolicy {
    pub version: u8,
    pub max_elapsed_ms: u32,
    pub max_turns: u32,
    pub max_depth: u8,
    pub parallel_missions: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<MissionBudgetCost>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionBudgetCost {
    pub max_units: u64,
    pub lead: u32,
    pub engineer: u32,
    pub reviewer: u32,
}

impl MissionBudgetPolicy {
    /// Display validation only. The native scheduler still owns admission.
    pub fn valid(&self) -> bool {
        self.version == 1 && self.max_elapsed_ms != 0 && self.max_turns != 0
            && (1..=32).contains(&self.max_depth)
            && self.cost.as_ref().is_none_or(|c|
                c.max_units != 0 && c.lead != 0 && c.engineer != 0 && c.reviewer != 0)
    }
}

// A damaged optional presentation must not invalidate the rest of the
// Workspace (including its existing Stop and approval controls). Preserve
// absence/null as legacy, reject unknown/malformed fields in the typed form.
fn budget_readback<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<MissionBudgetReadback>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Typed(MissionBudgetReadback),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(Option::<Wire>::deserialize(deserializer)?.map(|wire| match wire {
        Wire::Typed(MissionBudgetReadback::Configured { limits }) if limits.valid() =>
            MissionBudgetReadback::Configured { limits },
        Wire::Typed(MissionBudgetReadback::NoOptionalBudget {}) =>
            MissionBudgetReadback::NoOptionalBudget {},
        Wire::Typed(_) | Wire::Unknown(_) => MissionBudgetReadback::Unavailable {},
    }))
}

/// Last owner-authorized native scheduler observation, not live provider
/// or role-process telemetry, queue position, readiness or a launch grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionLocalStepCustody {
    SlotHeld,
    CancellationRequestedSlotHeld,
    UnconfirmedHandoff,
    NoLocalSlotHeld,
    Unavailable,
}

// Only exact scalar names are accepted. Legacy absence/null and malformed
// optional reports must never turn into "no slot" or invalidate Stop.
fn local_step_custody_readback<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<MissionLocalStepCustody>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Text(String),
        Unknown(serde::de::IgnoredAny),
    }
    use MissionLocalStepCustody as Custody;
    Ok(Option::<Wire>::deserialize(deserializer)?.map(|wire| match wire {
        Wire::Text(value) => match value.as_str() {
            "slot_held" => Custody::SlotHeld,
            "cancellation_requested_slot_held" => Custody::CancellationRequestedSlotHeld,
            "unconfirmed_handoff" => Custody::UnconfirmedHandoff,
            "no_local_slot_held" => Custody::NoLocalSlotHeld,
            _ => Custody::Unavailable,
        },
        Wire::Unknown(_) => Custody::Unavailable,
    }))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<MissionApproval>,
    pub phase: String,
    pub error: Option<String>,
    pub receipt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_review_setup_target: Option<TaskReviewSetupTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "budget_readback")]
    pub mission_budget_readback: Option<MissionBudgetReadback>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "local_step_custody_readback")]
    pub mission_local_step_custody: Option<MissionLocalStepCustody>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MissionRow {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionRow>,
    pub objective: String,
    pub lead: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_profile: Option<RunProfileView>,
    /// Local-only advisory channel for this exact Mission, never the primary chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<Value>,
    pub status: String,
    pub generation: u64,
    pub revision: u64,
    pub tasks: Vec<TaskRow>,
    /// Staging only; task review records are scoped to their task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<ReviewRow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    pub id: String,
    pub title: String,
    pub status: String,
    pub owner: Option<String>,
    pub worktree: Option<String>,
    pub review_rounds: Option<u8>,
    pub candidate: Option<String>,
    /// Known unmet predecessor IDs from this same mission's visible tasks.
    /// Empty or absent is not evidence of readiness or assignment eligibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_on_prerequisites: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<ReviewRow>,
}

/// Owner-authorized, read-only review provenance. The Lead decision is
/// independent of the reviewer verdict and must never be inferred by the client.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRow {
    pub round: usize,
    pub reviewer: String,
    pub attempt_id: String,
    pub commit: String,
    pub digest: String,
    pub decision: String,
    pub finding: Option<String>,
    pub reason: Option<String>,
    pub receipt_digests: Vec<String>,
    // Optional owner-only association. Legacy hash list stays exact; the
    // presence of this field is not evidence of acceptance or execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criterion_receipts: Option<Vec<CriterionReceiptRow>>,
    pub accepted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CriterionReceiptRow {
    pub criterion_id: String,
    pub receipt_digest: String,
}

/// Bounds only the new optional presentation across a complete Workspace.
/// The conservative cost covers both escaped JSON and visible, quoted text
/// plus fixed row markup. No extra alias/normalization or domain limit.
pub const MAX_REVIEW_CRITERION_PAIRS: usize = 128;
pub const MAX_REVIEW_CRITERION_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub struct ReviewCriterionBudget {
    pairs: usize,
    bytes: usize,
    exceeded: bool,
}

impl ReviewCriterionBudget {
    pub fn exceeded(&self) -> bool { self.exceeded }

    /// Reserve complete owner rows before cloning or rendering. The first
    /// overflow latches the whole Workspace's new association off. Existing
    /// legacy receipt lists remain independent of this presentation budget.
    pub fn reserve<'a>(&mut self, pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> bool {
        if self.exceeded { return false; }
        let next = (|| {
            let mut count = self.pairs;
            let mut bytes = self.bytes.checked_add(256)?;
            for (criterion, receipt) in pairs {
                count = count.checked_add(1)?;
                let cost = criterion.len().checked_mul(16)?
                    .checked_add(receipt.len().checked_mul(2)?)?.checked_add(512)?;
                bytes = bytes.checked_add(cost)?;
                if count > MAX_REVIEW_CRITERION_PAIRS || bytes > MAX_REVIEW_CRITERION_BYTES {
                    return None;
                }
            }
            Some((count, bytes))
        })();
        match next {
            Some((count, bytes)) if count > self.pairs => {
                self.pairs = count;
                self.bytes = bytes;
                true
            }
            Some(_) => false,
            None => { self.exceeded = true; false }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Command {
    pub request_id: String,
    pub action: String,
    pub project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    pub payload: Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn criterion_receipts_are_optional_owner_metadata_and_aggregate_budget_is_checked() {
        let old = json!({"round":1,"reviewer":"r","attemptId":"a","commit":"c","digest":"d",
            "decision":"pass","finding":null,"reason":null,"receiptDigests":["hash"],"accepted":false});
        let mut row = from_value::<ReviewRow>(old.clone()).unwrap();
        assert!(row.criterion_receipts.is_none());
        assert_eq!(to_value(&row).unwrap(), old);
        let mut nullable = old.clone();
        nullable["criterionReceipts"] = Value::Null;
        assert_eq!(to_value(from_value::<ReviewRow>(nullable).unwrap()).unwrap(), old);
        row.criterion_receipts = Some(vec![CriterionReceiptRow {
            criterion_id: "cà".into(), receipt_digest: "hash".into(),
        }]);
        let mut expected = old.clone();
        expected["criterionReceipts"] = json!([{"criterionId":"cà","receiptDigest":"hash"}]);
        assert_eq!(to_value(&row).unwrap(), expected);
        assert_eq!(from_value::<ReviewRow>(expected).unwrap(), row);

        let mut budget = ReviewCriterionBudget::default();
        for _ in 0..MAX_REVIEW_CRITERION_PAIRS {
            assert!(budget.reserve([("id", "hash")]));
        }
        assert!(!budget.exceeded());
        assert!(!budget.reserve([("extra", "hash")]));
        assert!(budget.exceeded() && !budget.reserve([("small", "hash")]));
        let mut budget = ReviewCriterionBudget::default();
        let long = "x".repeat(4096);
        for _ in 0..3 { assert!(budget.reserve([(long.as_str(), "hash")])); }
        assert!(!budget.exceeded());
        assert!(!budget.reserve([(long.as_str(), "hash")]));
        assert!(budget.exceeded());
    }

    #[test]
    fn command_preserves_opaque_ids_and_exact_receipt_scope() {
        let wire = json!({"requestId":"r/42", "projectId":"p%3A1", "action":"stop",
            "missionId":"工作 %3A", "generation":2, "expectedRevision":7,"payload":{}});
        let command = from_value::<Command>(wire.clone()).unwrap();
        assert_eq!(to_value(command).unwrap(), wire);
    }

    #[test]
    fn rejects_spoofed_authority_on_command_envelope() {
        let wire = json!({"requestId":"r", "projectId":"p", "action":"start",
            "actor":"owner", "payload":{}});
        assert!(from_value::<Command>(wire).is_err());
    }

    #[test]
    fn task_review_setup_target_is_additive_and_preserves_legacy_approval_bytes() {
        let old = r#"{"approval":{"id":"opaque-gate","summary":"old gate"},"phase":"awaiting_approval","error":null,"receipt":null}"#;
        let mut row: ExecutionRow = serde_json::from_str(old).unwrap();
        assert!(row.task_review_setup_target.is_none());
        assert_eq!(serde_json::to_string(&row).unwrap(), old);
        assert_eq!(serde_json::to_string(&ExecutionRow::default()).unwrap(),
                   r#"{"phase":"","error":null,"receipt":null}"#);
        let mut nullable: Value = serde_json::from_str(old).unwrap();
        nullable["taskReviewSetupTarget"] = Value::Null;
        let nullable: ExecutionRow = from_value(nullable).unwrap();
        assert_eq!(nullable, row);
        assert_eq!(serde_json::to_string(&nullable).unwrap(), old);

        let gate = serde_json::to_vec(&row.approval).unwrap();
        row.task_review_setup_target = Some(TaskReviewSetupTarget {
            base_commit: "a".repeat(40), candidate_commit: "b".repeat(40),
            candidate_digest: format!("sha256:{}", "c".repeat(64)),
        });
        let wire = to_value(&row).unwrap();
        assert_eq!(wire["taskReviewSetupTarget"], json!({
            "baseCommit":"a".repeat(40),"candidateCommit":"b".repeat(40),
            "candidateDigest":format!("sha256:{}", "c".repeat(64))
        }));
        assert_eq!(serde_json::to_vec(&row.approval).unwrap(), gate);
        assert_eq!(from_value::<ExecutionRow>(wire.clone()).unwrap(), row);

        // Model the old readback shape: unknown additive field ignored.
        #[derive(Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct LegacyExecutionRow {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            approval: Option<MissionApproval>,
            phase: String,
            error: Option<String>,
            receipt: Option<String>,
        }
        let legacy: LegacyExecutionRow = from_value(wire).unwrap();
        assert_eq!(serde_json::to_string(&legacy).unwrap(), old);
    }

    #[test]
    fn mission_local_step_custody_accepts_only_exact_scalar_and_preserves_legacy_wire() {
        use MissionLocalStepCustody as Custody;
        let old = json!({"phase":"lead.plan","receipt":"old-receipt","error":"old-error",
            "approval":{"id":"old-gate","summary":"old summary"}});
        let legacy = from_value::<ExecutionRow>(old.clone()).unwrap();
        assert_eq!(legacy.mission_local_step_custody, None);
        assert_eq!(to_value(&legacy).unwrap(), old);
        let mut null = old.clone();
        null["missionLocalStepCustody"] = Value::Null;
        assert_eq!(to_value(from_value::<ExecutionRow>(null).unwrap()).unwrap(), old);

        for (wire, expected) in [
            ("slot_held", Custody::SlotHeld),
            ("cancellation_requested_slot_held", Custody::CancellationRequestedSlotHeld),
            ("unconfirmed_handoff", Custody::UnconfirmedHandoff),
            ("no_local_slot_held", Custody::NoLocalSlotHeld),
            ("unavailable", Custody::Unavailable),
        ] {
            let mut raw = old.clone();
            raw["missionLocalStepCustody"] = json!(wire);
            let mut row = serde_json::from_str::<ExecutionRow>(&raw.to_string()).unwrap();
            assert_eq!(row.mission_local_step_custody, Some(expected));
            assert_eq!(to_value(&row).unwrap(), raw);
            row.mission_local_step_custody = None;
            assert_eq!(to_value(&row).unwrap(), old);
        }
        for malformed in [
            json!("future"), json!("SLOT_HELD"), json!("slot_held "), json!(""),
            json!(true), json!(0), json!(["slot_held"]),
            json!({"slot_held":null}), json!({"state":"no_local_slot_held"}),
        ] {
            let mut raw = old.clone();
            raw["missionLocalStepCustody"] = malformed;
            let mut row = serde_json::from_str::<ExecutionRow>(&raw.to_string()).unwrap();
            assert_eq!(row.mission_local_step_custody, Some(Custody::Unavailable));
            row.mission_local_step_custody = None;
            assert_eq!(to_value(&row).unwrap(), old);
        }
        let duplicate = r#"{"phase":"lead.plan","receipt":null,"error":null,
            "missionLocalStepCustody":"unconfirmed_handoff","missionLocalStepCustody":"slot_held"}"#;
        assert!(serde_json::from_str::<ExecutionRow>(duplicate).is_err());
        let decoded_duplicate = r#"{"phase":"lead.plan","receipt":null,"error":null,
            "missionLocalStepCustody":"unconfirmed_handoff","missionLocalStep\u0043ustody":"slot_held"}"#;
        assert!(serde_json::from_str::<ExecutionRow>(decoded_duplicate).is_err());
    }

    #[test]
    fn mission_budget_readback_distinguishes_saved_policy_off_and_unavailable_from_legacy() {
        let old = json!({"phase":"blocked","receipt":"old-receipt","error":"old-error",
            "approval":{"id":"old-gate","summary":"old summary"}});
        let mut row = from_value::<ExecutionRow>(old.clone()).unwrap();
        assert!(row.mission_budget_readback.is_none());
        assert_eq!(to_value(&row).unwrap(), old);
        let mut null = old.clone();
        null["missionBudgetReadback"] = Value::Null;
        assert_eq!(to_value(from_value::<ExecutionRow>(null).unwrap()).unwrap(), old);

        let configured = json!({"state":"configured","limits":{"version":1,
            "maxElapsedMs":60001,"maxTurns":12,"maxDepth":3,"parallelMissions":true,
            "cost":{"maxUnits":u64::MAX,"lead":2,"engineer":5,"reviewer":4}}});
        let mut wire = old.clone();
        wire["missionBudgetReadback"] = configured.clone();
        row = from_value(wire.clone()).unwrap();
        assert_eq!(to_value(&row).unwrap(), wire);
        assert_eq!(row.receipt.as_deref(), Some("old-receipt"));
        assert_eq!(row.approval.as_ref().unwrap().id, "old-gate");

        for malformed in [
            json!({"state":"future"}), json!(true), json!({"state":"configured"}),
            json!({"state":"noOptionalBudget","limits":configured["limits"]}),
            json!({"state":"unavailable","extra":true}),
        ] {
            let mut bad = old.clone();
            bad["missionBudgetReadback"] = malformed;
            let mut got = from_value::<ExecutionRow>(bad).unwrap();
            assert_eq!(got.mission_budget_readback, Some(MissionBudgetReadback::Unavailable {}));
            got.mission_budget_readback = None;
            assert_eq!(to_value(got).unwrap(), old);
        }
        for (field, value) in [("version",json!(2)),("maxTurns",json!(0)),
            ("maxElapsedMs",json!(0)),("maxDepth",json!(33)),("parallelMissions",json!("true")),
            ("cost",json!({"maxUnits":7,"lead":0,"engineer":1,"reviewer":1})),
            ("extra",json!("private"))] {
            let mut bad = wire.clone();
            bad["missionBudgetReadback"]["limits"][field] = value;
            assert_eq!(from_value::<ExecutionRow>(bad).unwrap().mission_budget_readback,
                Some(MissionBudgetReadback::Unavailable {}), "{field}");
        }
        let duplicate = wire.to_string().replace("\"maxTurns\":12", "\"maxTurns\":12,\"maxTurns\":13");
        assert_eq!(serde_json::from_str::<ExecutionRow>(&duplicate).unwrap().mission_budget_readback,
            Some(MissionBudgetReadback::Unavailable {}));
        wire["missionBudgetReadback"] = json!({"state":"noOptionalBudget"});
        assert_eq!(to_value(from_value::<ExecutionRow>(wire.clone()).unwrap()).unwrap(), wire);
        // The old reader still ignores the additive projection.
        #[derive(Deserialize, Serialize)]
        struct OldExecution {
            approval: Option<MissionApproval>,
            phase: String,
            error: Option<String>,
            receipt: Option<String>,
        }
        assert_eq!(to_value(from_value::<OldExecution>(wire).unwrap()).unwrap(), old);
    }

    #[test]
    fn unavailable_telemetry_is_neither_zero_nor_a_live_device() {
        let data = to_value(Workspace::default()).unwrap();
        assert!(data["router"].is_null());
        assert!(data["supervisor"].is_null());
        assert_eq!(data["capabilities"], json!([]));
    }
    #[test]
    fn legacy_rows_omit_review_history_and_new_rows_keep_exact_receipts() {
        let mut task = TaskRow::default();
        let old = to_value(&task).unwrap();
        assert!(old.get("reviews").is_none());
        assert_eq!(from_value::<TaskRow>(old).unwrap(), task);
        let wire = json!({"round":3,"attemptId":"a%3Aδ","reviewer":"reviewer/β","commit":"c1","digest":"d1","decision":"interrupted","finding":null,"reason":"quota","receiptDigests":["proof0"],"accepted":false});
        task.reviews.push(from_value(wire.clone()).unwrap());
        let mission = MissionRow {
            tasks: vec![task],
            ..Default::default()
        };
        let projected = to_value(&mission).unwrap();
        assert!(projected.get("reviews").is_none());
        assert_eq!(projected["tasks"][0]["reviews"][0], wire);
        assert_eq!(from_value::<MissionRow>(projected).unwrap(), mission);
    }

    #[test]
    fn workspace_roundtrip_preserves_distinct_same_title_task_rows() {
        // Synthetic readback using the ordinary one/two task IDs and
        // pending/assigned metadata shapes emitted by the server.
        let project_id = "sha256:4c92ce3babb53d978d3b98d59b1368c1724e365237465ff9cda3b5526d80d05d";
        let mission_id = "sha256:b815ff2c39b1ea0b69d5f9eae4c5ed49c8aa6d6819aea1fed26e323ef269b1fd";
        let title = "Check formatting";
        let wire = json!({
            "projectId":project_id,"projectPath":"/fixture/project","revision":7,
            "profiles":[],"capabilities":[],"router":null,"supervisor":null,"notice":null,
            "missions":[{
                "id":mission_id,"objective":"Check project formatting",
                "lead":format!("lead:{mission_id}"),"status":"running","generation":1,"revision":3,
                "tasks":[
                    {"id":"one","title":title,"status":"running",
                     "owner":"eng","worktree":"/fixture/worktrees/one",
                     "reviewRounds":0,"candidate":null},
                    {"id":"two","title":title,"status":"pending",
                     "owner":null,"worktree":null,"reviewRounds":0,"candidate":null}
                ]
            }]
        });
        // Exercise the text decoder used by browser readback, not only
        // serialization of a typed fixture.
        let decoded: Workspace = serde_json::from_str(&wire.to_string()).unwrap();
        assert_eq!(decoded.project_id, project_id);
        assert_eq!(decoded.missions.len(), 1);
        let mission = &decoded.missions[0];
        assert_eq!(mission.id, mission_id);
        assert_eq!(
            mission.tasks,
            vec![
                TaskRow {
                    id: "one".into(),
                    title: title.into(),
                    status: "running".into(),
                    owner: Some("eng".into()),
                    worktree: Some("/fixture/worktrees/one".into()),
                    review_rounds: Some(0),
                    ..Default::default()
                },
                TaskRow {
                    id: "two".into(),
                    title: title.into(),
                    status: "pending".into(),
                    review_rounds: Some(0),
                    ..Default::default()
                },
            ]
        );
        assert_eq!(to_value(decoded).unwrap(), wire);
    }

    #[test]
    fn task_prerequisite_projection_is_additive_and_omits_empty() {
        let old = to_value(TaskRow::default()).unwrap();
        assert!(old.get("waitingOnPrerequisites").is_none());
        let mut task = from_value::<TaskRow>(old.clone()).unwrap();
        assert!(task.waiting_on_prerequisites.is_empty());
        assert_eq!(to_value(&task).unwrap(), old);
        task.id = "dependent".into();
        task.status = "pending".into();
        task.waiting_on_prerequisites = vec!["z/β".into(), "a".into()];
        let new = to_value(&task).unwrap();
        assert_eq!(new["waitingOnPrerequisites"], json!(["z/β", "a"]));
        assert_eq!(from_value::<TaskRow>(new.clone()).unwrap(), task);

        // Like the old TaskRow, an older consumer without the new field
        // accepts unknown additive fields.
        #[derive(serde::Deserialize)]
        struct OlderTask {
            id: String,
            status: String,
        }
        let older: OlderTask = from_value(new).unwrap();
        assert_eq!(older.id, "dependent");
        assert_eq!(older.status, "pending");
    }

    #[test]
    fn eligibility_and_pins_are_additive_and_preserve_authority_fields() {
        let mut m = to_value(MissionRow::default()).unwrap();
        let mut p = to_value(ProfileRow::default()).unwrap();
        assert!(m.get("leadProfile").is_none() && p.get("eligibility").is_none());
        assert!(m.get("execution").is_none());
        m["execution"] = json!({"phase":"recovery","error":"Unconfirmed handoff","receipt":null});
        assert!(from_value::<MissionRow>(m.clone())
            .unwrap()
            .lead_profile
            .is_none());
        assert!(from_value::<ProfileRow>(p.clone())
            .unwrap()
            .eligibility
            .is_none());
        m["leadProfile"] = json!({"profileId":"lead/v%3A","profileVersion":4,
            "manifestDigest":"digest","provider":"local","runtime":"planning","model":"unavailable",
            "permissionMode":"supervised","current":false});
        p["eligibility"] = json!({"canStart":false,"reason":"native_unbound","runtime":"codex",
            "requestedGrants":3,"requestedSkills":2});
        assert_eq!(
            to_value(from_value::<MissionRow>(m.clone()).unwrap()).unwrap(),
            m
        );
        assert_eq!(
            to_value(from_value::<ProfileRow>(p.clone()).unwrap()).unwrap(),
            p
        );
    }

    #[test]
    fn requested_reasoning_wire_distinguishes_unrecorded_unset_and_selected() {
        let legacy = json!({"profileId":"native","profileVersion":4,
            "manifestDigest":"digest","provider":"codex","runtime":"codex",
            "model":"fixture","permissionMode":"ask","current":false});
        let old: RunProfileView = from_value(legacy.clone()).unwrap();
        assert!(old.requested_reasoning.is_none());
        assert_eq!(to_value(&old).unwrap(), legacy);

        let mut explicit_null = legacy.clone();
        explicit_null["requestedReasoning"] = Value::Null;
        let old: RunProfileView = from_value(explicit_null).unwrap();
        assert!(old.requested_reasoning.is_none());
        assert_eq!(to_value(old).unwrap(), legacy);

        for (state, expected) in [
            (json!({"state":"unset"}), RequestedReasoning::Unset),
            (json!({"state":"selected","effort":"high"}), RequestedReasoning::Selected("high".into())),
        ] {
            let mut full = legacy.clone();
            full["requestedReasoning"] = state;
            let pin: RunProfileView = from_value(full.clone()).unwrap();
            assert_eq!(pin.requested_reasoning.as_ref(), Some(&expected));
            assert_eq!(to_value(pin).unwrap(), full);
        }

        // An empty object or missing selected content is not verified unset.
        for malformed in [json!({}), json!({"state":"selected"})] {
            let mut wire = legacy.clone();
            wire["requestedReasoning"] = malformed;
            assert!(from_value::<RunProfileView>(wire).is_err());
        }
    }

    #[test]
    fn mission_budget_support_is_optional_presentation_not_legacy_payload_data() {
        let mut old = to_value(Workspace::default()).unwrap();
        assert!(old.get("missionBudgetV1").is_none());
        assert!(!from_value::<Workspace>(old.clone()).unwrap().mission_budget_v1);
        old["missionBudgetV1"] = json!(false);
        assert!(!from_value::<Workspace>(old.clone()).unwrap().mission_budget_v1);
        assert!(to_value(from_value::<Workspace>(old.clone()).unwrap())
            .unwrap().get("missionBudgetV1").is_none());
        old["missionBudgetV1"] = json!(true);
        let supported = from_value::<Workspace>(old.clone()).unwrap();
        assert!(supported.mission_budget_v1);
        assert_eq!(to_value(supported).unwrap(), old);
        old["missionBudgetV1"] = json!("true");
        assert!(from_value::<Workspace>(old).is_err());
    }

    #[test]
    fn mission_page_marker_is_optional_presentation_and_not_legacy_payload_data() {
        let old=to_value(Workspace {
            project_id:"p%3Aβ".into(), revision:9007199254740993,
            missions:vec![MissionRow {id:"older".into(),..Default::default()}],
            ..Default::default()
        }).unwrap();
        assert!(old.get("missionPageV1").is_none());
        assert!(!from_value::<Workspace>(old.clone()).unwrap().mission_page_v1);
        let mut wire=old.clone();
        wire["missionPageV1"]=json!(false);
        assert_eq!(to_value(from_value::<Workspace>(wire.clone()).unwrap()).unwrap(),old);
        wire["missionPageV1"]=json!(true);
        let current=from_value::<Workspace>(wire.clone()).unwrap();
        assert!(current.mission_page_v1);
        assert_eq!(to_value(&current).unwrap(),wire);
        for malformed in [json!("true"),json!(0),json!(null),json!({}),json!([])] {
            let mut bad=wire.clone();bad["missionPageV1"]=malformed;
            assert!(from_value::<Workspace>(bad).is_err());
        }
        let mut duplicate=serde_json::to_string(&old).unwrap();
        assert_eq!(duplicate.pop(),Some('}'));
        duplicate.push_str(r#","missionPageV1":false,"missionPageV1":true}"#);
        assert!(serde_json::from_str::<Workspace>(&duplicate).is_err());
        #[derive(Deserialize)]
        #[serde(rename_all="camelCase")]
        struct OldReader {project_id:String,revision:u64,missions:Vec<MissionRow>}
        let historical:OldReader=from_value(wire).unwrap();
        assert_eq!(historical.project_id,current.project_id);
        assert_eq!(historical.revision,current.revision);
        assert_eq!(historical.missions,current.missions);
    }

    #[test]
    fn mission_advisory_is_optional_and_does_not_replace_primary() {
        let mut wire = to_value(Workspace {
            supervisor: Some(json!({"threadId":"primary"})),
            missions: vec![MissionRow {
                id: "m%3A".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
        assert!(wire["missions"][0].get("supervisor").is_none());
        let prior = from_value::<Workspace>(wire.clone()).unwrap();
        assert!(prior.missions[0].supervisor.is_none());
        wire["missions"][0]["supervisor"] =
            json!({"threadId":"opaque:β","missionId":"m%3A","localOnly":true});
        let current = from_value::<Workspace>(wire.clone()).unwrap();
        assert_eq!(to_value(current).unwrap(), wire);
        assert_eq!(wire["supervisor"]["threadId"], "primary");
    }
    #[test]
    fn preflight_is_optional_and_unknown_counts_are_not_zero() {
        let mut p = to_value(ProfileRow::default()).unwrap();
        assert!(p.get("preflight").is_none());
        assert!(from_value::<ProfileRow>(p.clone())
            .unwrap()
            .preflight
            .is_none());
        p["preflight"] = json!({"profileId":"pilot%3Aβ","profileVersion":2,"checkedRevision":19,"decision":"blocked",
            "scope":"operator_unbound","transport":"not_approved","manifestDigest":null,"effectiveGrants":null,"loadedSkills":null});
        let d = from_value::<ProfileRow>(p.clone()).unwrap();
        assert!(d.preflight.as_ref().unwrap().effective_grants.is_none());
        assert_eq!(to_value(d).unwrap(), p);
        p["preflight"]["effectiveGrants"] = json!(0);
        let d = from_value::<ProfileRow>(p.clone()).unwrap();
        assert_eq!(d.preflight.as_ref().unwrap().effective_grants, Some(0));
        assert_eq!(to_value(d).unwrap(), p);
    }
}
