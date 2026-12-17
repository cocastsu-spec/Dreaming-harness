//! The public projection is not the persisted domain model. Never return
//! provider credentials, raw tool data, or ungranted conversations here.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod appearance;
pub mod fork_draft;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub project_id: String,
    pub project_path: String,
    pub revision: u64,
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

/// The exact verified planning revision. Never substitute current profile data.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunProfileView {
    pub profile_id: String,
    pub profile_version: u64,
    pub manifest_digest: String,
    pub runtime: String,
    pub provider: String,
    pub model: String,
    pub permission_mode: String,
    pub current: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MissionApproval {
    pub id: String,
    pub summary: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<MissionApproval>,
    pub phase: String,
    pub error: Option<String>,
    pub receipt: Option<String>,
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
    pub accepted: bool,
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
