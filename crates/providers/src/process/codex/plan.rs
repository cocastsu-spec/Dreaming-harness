//! An app-server plan update replaces the previous list. It isn't a tool
//! invocation, a proposed patch, proof of progress or permission to act.
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ReportedPlan(Vec<Step>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Step {
    status: Status,
    step: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    Pending,
    InProgress,
    Completed,
}

impl ReportedPlan {
    // Only display step text and documented status. Do not store a raw
    // notification, explanation, reasoning stream, provider or session IDs.
    // Clear instead of clipping a list and reporting a misleading count.
    pub(super) fn read(value: &Value) -> Option<Self> {
        let rows = value.as_array().filter(|r| (1..=20).contains(&r.len()))?;
        let mut plan = Vec::with_capacity(rows.len());
        for row in rows {
            let status = match row["status"].as_str()? {
                "pending" => Status::Pending,
                "inProgress" => Status::InProgress,
                "completed" => Status::Completed,
                _ => return None,
            };
            let step = row["step"].as_str()?;
            if step.len() > 512 || step.trim().is_empty() || step.chars().any(|c|
                c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')) {
                return None;
            }
            plan.push(Step {
                status,
                step: step.to_owned(),
            });
        }
        let plan = Self(plan);
        (serde_json::to_vec(&plan).ok()?.len() <= 4096).then_some(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn plan_is_bounded_complete_and_not_a_copy_of_native_metadata() {
        let row = json!({"step":"Review β","status":"pending","private":"PRIVATE"});
        let snapshot = ReportedPlan::read(&json!([row])).unwrap();
        assert_eq!(
            serde_json::to_value(snapshot).unwrap(),
            json!([{"step":"Review β","status":"pending"}])
        );
        for invalid in [
            Value::Null,
            json!([]),
            json!([row,{"step":"unfinished"}]),
            json!([{"step":"fake","status":"failed"}]),
            json!([{"step":"fake","status":{"pending":null}}]),
            json!([{"step":" \t ","status":"completed"}]),
            json!([{"step":"a\u{202e}b","status":"inProgress"}]),
            json!([{"step":"界".repeat(172),"status":"completed"}]),
            Value::Array(vec![row; 21]),
            Value::Array(vec![json!({"status":"pending","step":"\"".repeat(512)}); 4]),
        ] {
            assert!(ReportedPlan::read(&invalid).is_none());
        }
    }
}
