//! Read the existing, owner-bound project snapshot. No independent memory
//! authority, transcript, tool log, profile, finding, mutation or schema.
use super::{Project, Service};
use crate::native::project_knowledge::inventory::{
    Kind, Record, MAX_CORPUS_BYTES, MAX_RECORDS, MAX_RECORD_BYTES,
};
use dreaming_slp::sha256;
use dreaming_store::{Error, Snapshot};
use std::collections::BTreeSet;

impl Service {
    /// Use only with the same trusted host/project authorization as the
    /// workspace view. The returned revision and rows come from one SQLite
    /// snapshot. A consumer must not treat these labels as a delivery grant.
    pub(crate) fn knowledge_records(&self) -> Result<(u64, Vec<Record>), Error> {
        let snapshot = self.store.read::<Project>()?;
        inventory(&self.id, snapshot)
    }
}

fn mission_id_valid(id: &str) -> bool {
    id.strip_prefix("sha256:").is_some_and(|value| {
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn inventory(project_id: &str, snapshot: Snapshot<Project>) -> Result<(u64, Vec<Record>), Error> {
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    let mut remaining = MAX_CORPUS_BYTES;
    let mut append = |mission_id: &str,
                      task_id: Option<&str>,
                      kind: Kind,
                      objective: &str|
     -> Result<(), Error> {
        // Fail closed rather than report a partial corpus under the same stamp.
        if rows.len() >= MAX_RECORDS
            || objective.trim().is_empty()
            || objective.len() > MAX_RECORD_BYTES
            || objective.contains('\0')
            || !mission_id_valid(mission_id)
            || task_id
                .is_some_and(|id| id.trim().is_empty() || id.len() > 4096 || id.contains('\0'))
        {
            return Err(Error::Invalid);
        }
        // The opaque identifier incorporates project, mission and task IDs;
        // never encode objective text or arbitrary provider IDs in the label.
        let key = serde_json::to_vec(&(
            "dreaming-project-knowledge-v1",
            project_id,
            mission_id,
            task_id,
        ))?;
        let prefix = if task_id.is_some() { "task" } else { "mission" };
        let source_id = format!("{prefix}:{}", sha256(&key));
        if !ids.insert(source_id.clone()) {
            return Err(Error::Invalid);
        }
        let task_id = task_id.map(|_| source_id.clone());
        let charge = source_id.len()
            + mission_id.len()
            + task_id.as_ref().map_or(0, String::len)
            + objective.len();
        remaining = remaining.checked_sub(charge).ok_or(Error::Invalid)?;
        rows.push(Record {
            source_id,
            mission_id: mission_id.to_owned(),
            task_id,
            kind,
            text: objective.to_owned(),
        });
        Ok(())
    };

    for mission in &snapshot.state.missions {
        append(
            mission.id(),
            None,
            Kind::MissionObjective,
            mission.objective(),
        )?;
        for (task_id, task) in mission.tasks() {
            if &task.spec.id != task_id {
                return Err(Error::Invalid);
            }
            append(
                mission.id(),
                Some(task_id),
                Kind::TaskObjective,
                &task.spec.objective,
            )?;
        }
    }
    Ok((snapshot.revision, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::OWNER;
    use dreaming_slp::{Action, Criterion, ManifestPin, Mission, TaskSpec};

    fn sample_mission() -> Mission {
        let mut mission = Mission::new(
            sha256(b"fixture-mission"),
            "Inspect checkout rounding \u{111}úng.".into(),
            "PRIVATE-LEAD-FIXTURE".into(),
            1,
        )
        .unwrap();
        mission
            .apply(
                "PRIVATE-LEAD-FIXTURE",
                0,
                Action::Start {
                    manifest: ManifestPin {
                        profile_id: "PRIVATE-PROFILE-FIXTURE".into(),
                        profile_version: 1,
                        manifest_digest: sha256(b"profile"),
                    },
                },
            )
            .unwrap();
        let criterion = Criterion {
            id: "check".into(),
            oracle: "PRIVATE-ORACLE-FIXTURE".into(),
            expected: "PRIVATE-RESULT-FIXTURE".into(),
        };
        mission
            .apply(
                "PRIVATE-LEAD-FIXTURE",
                mission.revision(),
                Action::Plan {
                    tasks: vec![TaskSpec {
                        id: "task-name/with:purpose β".into(),
                        objective: "Test currency conversion.".into(),
                        dependencies: vec![],
                        criteria: vec![criterion.clone()],
                    }],
                    integration: vec![criterion],
                },
            )
            .unwrap();
        mission
    }

    type Row = (String, String, Option<String>, Kind, String);

    fn checked_read(service: &Service) -> (u64, Vec<Row>) {
        let database = service.data.join("dreaming.sqlite3");
        let before = std::fs::read(&database).unwrap();
        let (revision, rows) = service.knowledge_records().unwrap();
        assert_eq!(std::fs::read(&database).unwrap(), before);
        (
            revision,
            rows.into_iter()
                .map(|row| {
                    (
                        row.source_id,
                        row.mission_id,
                        row.task_id,
                        row.kind,
                        row.text,
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn current_owner_objectives_survive_restart_without_writing_or_readback() {
        let home = tempfile::tempdir().unwrap();
        let original = home.path().join("project-a");
        let other = home.path().join("project-b");
        let data = home.path().join("data");
        std::fs::create_dir(&original).unwrap();
        std::fs::create_dir(&other).unwrap();
        let mut service = Service::open(&data, &original).unwrap();
        assert_eq!(checked_read(&service), (0, vec![]));
        service
            .store
            .mutate(
                OWNER,
                "fixture-knowledge",
                &"fixture",
                |snapshot: &mut Snapshot<Project>, _| {
                    snapshot.state.missions.push(sample_mission());
                    Ok(())
                },
            )
            .unwrap();
        service
            .store
            .chat_write(&"PRIVATE-TRANSCRIPT-FIXTURE")
            .unwrap();

        let before = checked_read(&service);
        assert_eq!(before.0, 1);
        assert_eq!(before.1.len(), 2);
        let mission = &before.1[0];
        let task = &before.1[1];
        assert!(mission.0.starts_with("mission:sha256:"));
        assert!(task.0.starts_with("task:sha256:"));
        assert_ne!(mission.0, task.0);
        assert!(!task.0.contains("task-name"));
        assert_eq!(mission.1, sha256(b"fixture-mission"));
        assert_eq!(mission.1, task.1);
        assert!(mission.2.is_none());
        assert_eq!(task.2.as_ref(), Some(&task.0));
        assert_eq!(
            (mission.3, mission.4.as_str()),
            (
                Kind::MissionObjective,
                "Inspect checkout rounding \u{111}úng."
            )
        );
        assert_eq!(
            (task.3, task.4.as_str()),
            (Kind::TaskObjective, "Test currency conversion.")
        );
        drop(service);

        assert!(Service::open(&data, &other).is_err());
        let saved = Service::open(&data, &original).unwrap();
        assert_eq!(checked_read(&saved), before);
        assert_eq!(
            saved.store.chat_read::<String>().unwrap(),
            "PRIVATE-TRANSCRIPT-FIXTURE"
        );
        let other = Service::open(&home.path().join("isolated-data"), &other).unwrap();
        assert_eq!(checked_read(&other), (0, vec![]));
    }

    #[test]
    fn duplicate_and_over_budget_sources_do_not_produce_partial_inventory() {
        let mission = sample_mission();
        let duplicate = Project {
            missions: vec![mission.clone(), mission],
            ..Project::default()
        };
        assert!(matches!(
            inventory(
                "fixture",
                Snapshot {
                    revision: 1,
                    state: duplicate
                }
            ),
            Err(Error::Invalid),
        ));

        let many = |count, size| Project {
            missions: (0..count)
                .map(|n| {
                    Mission::new(
                        sha256(format!("mission-{n}").as_bytes()),
                        "a".repeat(size),
                        "lead".into(),
                        1,
                    )
                    .unwrap()
                })
                .collect(),
            ..Project::default()
        };
        for too_large in [
            many(MAX_RECORDS + 1, 1),
            many(MAX_RECORDS, MAX_RECORD_BYTES),
        ] {
            assert!(matches!(
                inventory(
                    "fixture",
                    Snapshot {
                        revision: 1,
                        state: too_large
                    }
                ),
                Err(Error::Invalid),
            ));
        }
    }
}
