//! Harness 7 reviewable intent and criterion definitions.
//! Read-only qualification data. Validation neither approves a rubric nor
//! verifies any result, resolves an oracle, or authorizes an operation.

use std::collections::BTreeSet;

pub const SCHEMA_V1: u16 = 1;
const MAX_FIELDS: usize = 64;
const MAX_LABEL_BYTES: usize = 2_048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub goal: String,
    pub user_outcome: String,
    pub non_goals: Vec<String>,
    /// A draft can record open questions, but it cannot be reviewed until resolved.
    pub unresolved: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub id: String,
    pub description: String,
}

/// Required kind of evidence, not an assertion that such evidence exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    ControlledFixture,
    BrowserPreview,
    NativeProvider,
    WindowsWebView2,
    IntegratedTree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Equal,
    AtMost,
    LessThan,
    AtLeast,
    GreaterThan,
}

/// Numeric observables use integer base units to give the threshold one meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Bytes,
    Microseconds,
    Count,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Succeeds,
    Denied,
    Unchanged,
    Present,
    Absent,
}

/// One authoritative expectation; Given/When remain context for the reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expectation {
    Outcome(Outcome),
    Quantity {
        relation: Relation,
        magnitude: u64,
        unit: Unit,
    },
    ExactText(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftCriterion {
    pub id: String,
    /// Criterion revision, independent from the containing spec revision.
    pub revision: u64,
    pub scope_id: String,
    pub given: String,
    pub when: String,
    pub observable_id: String,
    pub expectation: Expectation,
    pub surface: Surface,
    /// Opaque lookup ID for a reviewer-designated oracle. Not a command or path.
    pub oracle_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSpec {
    pub schema: u16,
    pub id: String,
    pub revision: u64,
    pub intent: Intent,
    pub scopes: Vec<Scope>,
    pub criteria: Vec<DraftCriterion>,
}

/// Issued by shape and semantic validation only; does not mean owner approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewableSpec {
    id: String,
    revision: u64,
    intent: Intent,
    scopes: Vec<Scope>,
    criteria: Vec<Criterion>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Criterion(DraftCriterion);

impl Criterion {
    pub fn definition(&self) -> &DraftCriterion {
        &self.0
    }
}

impl ReviewableSpec {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn intent(&self) -> &Intent {
        &self.intent
    }

    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    pub fn criteria(&self) -> &[Criterion] {
        &self.criteria
    }

    pub fn criterion(&self, id: &str) -> Option<&Criterion> {
        self.criteria.iter().find(|item| item.0.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    UnsupportedSchema,
    InvalidSpec(&'static str),
    UnresolvedIntent,
    InvalidScope { row: usize, field: &'static str },
    DuplicateScope { row: usize },
    InvalidCriterion { row: usize, field: &'static str },
    DuplicateCriterion { row: usize },
    UnknownScope { row: usize },
}

fn identifier(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[bytes.len() - 1] != b'-'
        && !value.contains("--")
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn label(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_LABEL_BYTES
        && !value.chars().any(char::is_control)
}

fn expectation(value: &Expectation) -> bool {
    match value {
        Expectation::ExactText(value) => label(value),
        Expectation::Quantity {
            relation: Relation::LessThan,
            magnitude: 0,
            ..
        }
        | Expectation::Quantity {
            relation: Relation::GreaterThan,
            magnitude: u64::MAX,
            ..
        } => false,
        _ => true,
    }
}

/// Copy-or-revise a draft, then validate the resulting revision separately.
/// Supersession, owner review and stale-evidence handling live outside this type.
impl TryFrom<DraftSpec> for ReviewableSpec {
    type Error = Invalid;

    fn try_from(draft: DraftSpec) -> Result<Self, Self::Error> {
        if draft.schema != SCHEMA_V1 {
            return Err(Invalid::UnsupportedSchema);
        }
        if !identifier(&draft.id) {
            return Err(Invalid::InvalidSpec("id"));
        }
        if draft.revision == 0 {
            return Err(Invalid::InvalidSpec("revision"));
        }
        if !label(&draft.intent.goal) {
            return Err(Invalid::InvalidSpec("intent.goal"));
        }
        if !label(&draft.intent.user_outcome) {
            return Err(Invalid::InvalidSpec("intent.user_outcome"));
        }
        if !draft.intent.unresolved.is_empty() {
            return Err(Invalid::UnresolvedIntent);
        }
        if draft.intent.non_goals.len() > MAX_FIELDS
            || !draft.intent.non_goals.iter().all(|x| label(x))
        {
            return Err(Invalid::InvalidSpec("intent.non_goals"));
        }
        if !(1..=MAX_FIELDS).contains(&draft.scopes.len()) {
            return Err(Invalid::InvalidSpec("scopes"));
        }
        if !(1..=MAX_FIELDS).contains(&draft.criteria.len()) {
            return Err(Invalid::InvalidSpec("criteria"));
        }
        let mut scopes = BTreeSet::new();
        for (row, scope) in draft.scopes.iter().enumerate() {
            if !identifier(&scope.id) {
                return Err(Invalid::InvalidScope { row, field: "id" });
            }
            if !label(&scope.description) {
                return Err(Invalid::InvalidScope {
                    row,
                    field: "description",
                });
            }
            if !scopes.insert(scope.id.as_str()) {
                return Err(Invalid::DuplicateScope { row });
            }
        }
        let mut criteria = BTreeSet::new();
        for (row, rule) in draft.criteria.iter().enumerate() {
            for (field, valid) in [
                ("id", identifier(&rule.id)),
                ("revision", rule.revision > 0),
                ("scope_id", identifier(&rule.scope_id)),
                ("given", label(&rule.given)),
                ("when", label(&rule.when)),
                ("observable_id", identifier(&rule.observable_id)),
                ("expectation", expectation(&rule.expectation)),
                ("oracle_id", identifier(&rule.oracle_id)),
            ] {
                if !valid {
                    return Err(Invalid::InvalidCriterion { row, field });
                }
            }
            if !criteria.insert(rule.id.as_str()) {
                return Err(Invalid::DuplicateCriterion { row });
            }
            if !scopes.contains(rule.scope_id.as_str()) {
                return Err(Invalid::UnknownScope { row });
            }
        }
        Ok(Self {
            id: draft.id,
            revision: draft.revision,
            intent: draft.intent,
            scopes: draft.scopes,
            criteria: draft.criteria.into_iter().map(Criterion).collect(),
        })
    }
}

fn fixture() -> DraftSpec {
    DraftSpec {
        schema: SCHEMA_V1,
        id: "queue-burst".into(),
        revision: 1,
        intent: Intent {
            goal: "Finish this bounded queue burst without dropping a job".into(),
            user_outcome: "All jobs are accounted for in the fixture".into(),
            non_goals: vec!["No claim about native throughput".into()],
            unresolved: vec![],
        },
        scopes: vec![Scope {
            id: "batch-fixture".into(),
            description: "A deterministic queue that is empty before the burst".into(),
        }],
        criteria: vec![DraftCriterion {
            id: "dropped-jobs".into(),
            revision: 2,
            scope_id: "batch-fixture".into(),
            given: "An empty queue and the expected unique job IDs".into(),
            when: "The fixture submits one burst and drains the queue".into(),
            observable_id: "missing-completion-count".into(),
            expectation: Expectation::Quantity {
                relation: Relation::Equal,
                magnitude: 0,
                unit: Unit::Count,
            },
            surface: Surface::ControlledFixture,
            oracle_id: "queue-count-oracle".into(),
        }],
    }
}

/// A local validation smoke, not a product acceptance or provider run.
pub fn smoke() -> bool {
    let valid = fixture();
    let mut invalid = valid.clone();
    invalid.criteria[0].scope_id = "missing-scope".into();
    matches!(
        ReviewableSpec::try_from(invalid),
        Err(Invalid::UnknownScope { row: 0 })
    ) && ReviewableSpec::try_from(valid).is_ok_and(|spec| {
        spec.criterion("dropped-jobs")
            .is_some_and(|rule| {
                let definition = rule.definition();
                definition.surface == Surface::ControlledFixture
                    && definition.observable_id == "missing-completion-count"
                    && definition.expectation
                        == (Expectation::Quantity {
                            relation: Relation::Equal,
                            magnitude: 0,
                            unit: Unit::Count,
                        })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unmapped_scope_but_accepts_a_reviewable_intent() {
        assert!(smoke());
    }

    #[test]
    fn keeps_criterion_version_distinct_from_spec_version() {
        let spec = ReviewableSpec::try_from(fixture()).unwrap();
        assert_eq!(spec.id(), "queue-burst");
        assert_eq!(spec.revision(), 1);
        assert_eq!(spec.intent().non_goals.len(), 1);
        assert_eq!(spec.scopes().len(), 1);
        assert_eq!(spec.criteria()[0].definition().revision, 2);
        assert!(spec.criterion("unregistered").is_none());
    }

    #[test]
    fn unresolved_or_incomplete_intent_cannot_be_reviewed() {
        let mut draft = fixture();
        draft.intent.unresolved.push("How large is the burst?".into());
        assert_eq!(ReviewableSpec::try_from(draft), Err(Invalid::UnresolvedIntent));
        let mut draft = fixture();
        draft.intent.user_outcome = " ".into();
        assert_eq!(
            ReviewableSpec::try_from(draft),
            Err(Invalid::InvalidSpec("intent.user_outcome"))
        );
    }

    #[test]
    fn rejects_unknown_schema_and_zero_revision() {
        let mut draft = fixture();
        draft.schema = 2;
        assert_eq!(ReviewableSpec::try_from(draft), Err(Invalid::UnsupportedSchema));
        let mut draft = fixture();
        draft.revision = 0;
        assert_eq!(
            ReviewableSpec::try_from(draft),
            Err(Invalid::InvalidSpec("revision"))
        );
    }

    #[test]
    fn duplicate_scope_and_criterion_ids_are_ambiguous() {
        let mut draft = fixture();
        draft.scopes.push(draft.scopes[0].clone());
        assert_eq!(
            ReviewableSpec::try_from(draft),
            Err(Invalid::DuplicateScope { row: 1 })
        );
        let mut draft = fixture();
        draft.criteria.push(draft.criteria[0].clone());
        draft.criteria[1].revision += 1;
        assert_eq!(
            ReviewableSpec::try_from(draft),
            Err(Invalid::DuplicateCriterion { row: 1 })
        );
    }

    #[test]
    fn refuses_command_shaped_oracle_and_impossible_numeric_threshold() {
        let mut draft = fixture();
        draft.criteria[0].oracle_id = "cargo test".into();
        assert_eq!(
            ReviewableSpec::try_from(draft),
            Err(Invalid::InvalidCriterion { row: 0, field: "oracle_id" })
        );
        let mut draft = fixture();
        draft.criteria[0].expectation = Expectation::Quantity {
            relation: Relation::LessThan,
            magnitude: 0,
            unit: Unit::Count,
        };
        assert_eq!(
            ReviewableSpec::try_from(draft),
            Err(Invalid::InvalidCriterion { row: 0, field: "expectation" })
        );
    }

    #[test]
    fn supports_vietnamese_context_and_preserves_non_fixture_requirement() {
        let mut draft = fixture();
        draft.intent.user_outcome = "Không mất tác vụ".into();
        draft.criteria[0].surface = Surface::WindowsWebView2;
        let spec = ReviewableSpec::try_from(draft).unwrap();
        assert_eq!(spec.intent().user_outcome, "Không mất tác vụ");
        assert_eq!(
            spec.criteria()[0].definition().surface,
            Surface::WindowsWebView2
        );
    }
}
