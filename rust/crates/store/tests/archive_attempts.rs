//! R1 relationships on disposable exports built from the actual migration DDL.
use dreaming_store::archive::{migrate, rollback, History};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::tempdir;

fn install(db: &Connection, migration: &str, table: &str) {
    let prefix = format!("CREATE TABLE {table} (");
    let (_, rest) = migration.split_once(&prefix).unwrap();
    let (ddl, _) = rest.split_once('\x60').unwrap();
    db.execute_batch(&format!("{prefix}{ddl}")).unwrap();
}

fn snapshot(root: &Path, reviews: bool, change: &str) -> (PathBuf, String) {
    let source = root.join("t3.snapshot.sqlite3");
    let db = Connection::open(&source).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")
        .unwrap();
    let core = include_str!("../../../../apps/server/src/persistence/Migrations/120_SlpCore.ts");
    for table in [
        "slp_missions",
        "slp_tasks",
        "slp_attempts",
        "slp_assignments",
    ] {
        install(&db, core, table);
    }
    db.execute_batch(
        "
        INSERT INTO slp_missions VALUES
            ('p','m','owner','Goal','{}',5,3,'RUNNING'),
            ('p','M','other','Hidden','{}',5,3,'RUNNING'),
            ('P','m','owner','Excluded','{}',5,3,'RUNNING');
        INSERT INTO slp_tasks VALUES
            ('p','m','task','a%3A💡','ACCEPTED'),
            ('p','M','task','a%3A💡','BLOCKED'),
            ('P','m','task','a%3A💡','BLOCKED');
        INSERT INTO slp_attempts VALUES
            ('p','m','task','z-first'), ('p','m','task','a%3A💡'),
            ('p','M','task','a%3A💡'), ('P','m','task','a%3A💡');
        INSERT INTO slp_assignments VALUES
            ('stable','p','m','task','a%3A💡','author','private-checkout',3,0);
    ",
    )
    .unwrap();
    if reviews {
        let review = include_str!(
            "../../../../apps/server/src/persistence/Migrations/122_SlpMissionReview.ts"
        );
        let authority = include_str!(
            "../../../../apps/server/src/persistence/Migrations/134_SlpRoleAuthority.ts"
        );
        install(&db, core, "slp_operations");
        install(&db, review, "slp_mission_review_attempts");
        install(&db, authority, "slp_task_lineages");
        install(&db, authority, "slp_role_actors");
        db.execute_batch("
            INSERT INTO slp_operations VALUES
                ('r-old','p','m','owner','slp.review.request','k1','hash','{}'),
                ('r-current','p','m','owner','slp.review.request','k2','hash','{}');
            INSERT INTO slp_task_lineages VALUES ('L','p','m','task',6);
            INSERT INTO slp_mission_review_attempts
                (project_id,mission_id,task_id,attempt_id,previous_attempt_id,
                 graph_version,base_commit,contract_version,criterion_version,
                 assignment_id,engineer_id,workspace_ref,dependencies_json,review_id,
                 review_decision_json,acceptance_json) VALUES
                ('p','m','task','z-first',NULL,1,'base',1,1,'stable','author',
                 'private-checkout','[]','r-old','{\"finding\":\"private-note\"}',NULL),
                ('p','m','task','a%3A💡','z-first',1,'base',1,1,'stable','author',
                 'private-checkout','[]','r-current','{}','{}'),
                ('p','M','task','a%3A💡',NULL,1,'base',1,1,'Hidden','Hidden','Hidden','[]','hidden',NULL,NULL),
                ('P','m','task','a%3A💡',NULL,1,'base',1,1,'Excluded','Excluded','Excluded','[]','excluded',NULL,NULL);
        ").unwrap();
    }
    db.execute_batch(change).unwrap();
    drop(db);
    let digest = format!("{:x}", Sha256::digest(fs::read(&source).unwrap()));
    (source, digest)
}

#[test]
fn revision_retains_both_subjects_and_no_private_bodies_or_other_owners() {
    let root = tempdir().unwrap();
    let (src, digest) = snapshot(root.path(), true, "");
    let bytes = fs::read(&src).unwrap();
    let archive = root.path().join("archive");
    let h = migrate(&src, &archive, &digest, "p", "owner").unwrap();
    assert_eq!(h.missions.len(), 1);
    let t = &h.missions[0].tasks[0];
    assert_eq!(t.consumed_review_rounds, Some(6));
    assert_eq!(
        (t.review_decisions, t.accepted_attempts),
        (Some(2), Some(1))
    );
    let attempts = t.attempt_history.as_ref().unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].id, t.attempt_id);
    let newer = attempts[0].review.as_ref().unwrap();
    let older = attempts[1].review.as_ref().unwrap();
    assert_eq!(newer.previous_attempt_id.as_ref(), Some(&attempts[1].id));
    assert!(older.previous_attempt_id.is_none());
    assert_eq!(older.assignment_id, "stable");
    assert_eq!(older.assignment_id, newer.assignment_id);
    assert_eq!(older.review_id.as_deref(), Some("r-old"));
    assert_eq!(newer.review_id.as_deref(), Some("r-current"));
    assert!(newer.decision_recorded && older.decision_recorded);
    assert!(newer.acceptance_recorded && !older.acceptance_recorded);
    let body = fs::read_to_string(archive.join("history.v1.json")).unwrap();
    for hidden in ["private-", "Hidden", "Excluded", "hidden", "excluded"] {
        assert!(!body.contains(hidden));
    }
    assert_eq!(serde_json::from_str::<History>(&body).unwrap(), h);
    let out = root.path().join("restored.snapshot.sqlite3");
    rollback(&archive, &out, &digest).unwrap();
    assert_eq!(fs::read(&src).unwrap(), bytes);
    assert_eq!(fs::read(&out).unwrap(), bytes);
    assert!(!src.with_extension("sqlite3-wal").exists());
}

#[test]
fn older_exports_distinguish_absent_attempts_and_pre_review_rows() {
    for present in [false, true] {
        let root = tempdir().unwrap();
        let (src, digest) = snapshot(
            root.path(),
            false,
            if present {
                ""
            } else {
                "DROP TABLE slp_attempts"
            },
        );
        let h = migrate(&src, &root.path().join("archive"), &digest, "p", "owner").unwrap();
        let t = &h.missions[0].tasks[0];
        assert!(t.review_decisions.is_none() && t.consumed_review_rounds.is_none());
        if present {
            let attempts = t.attempt_history.as_ref().unwrap();
            assert_eq!(attempts.len(), 2);
            assert!(attempts.iter().all(|a| a.review.is_none()));
        } else {
            let json = serde_json::to_string(&h).unwrap();
            assert!(!json.contains("attempt_history"));
            assert_eq!(serde_json::from_str::<History>(&json).unwrap(), h);
        }
    }
}

#[test]
fn missing_current_or_duplicate_or_orphan_or_cycle_cannot_publish_an_index() {
    for invalid in [
        "UPDATE slp_tasks SET current_attempt_id='absent'",
        "UPDATE slp_assignments SET project_id='P'",
        "UPDATE slp_assignments SET mission_id='M'",
        "UPDATE slp_assignments SET task_id='Task'",
        "UPDATE slp_assignments SET attempt_id='missing'",
        "DELETE FROM slp_attempts WHERE attempt_id='z-first'",
        "DELETE FROM slp_mission_review_attempts WHERE attempt_id='z-first'",
        "UPDATE slp_mission_review_attempts SET previous_attempt_id='a%3A💡' WHERE attempt_id='z-first'",
        "ALTER TABLE slp_attempts RENAME TO original; CREATE TABLE slp_attempts AS SELECT * FROM original UNION ALL SELECT * FROM original;",
        "ALTER TABLE slp_mission_review_attempts RENAME COLUMN previous_attempt_id TO wrong",
    ] {
        let root=tempdir().unwrap();
        let (src,digest)=snapshot(root.path(),true,invalid);
        let raw=fs::read(&src).unwrap();
        let archive=root.path().join("archive");
        assert!(migrate(&src,&archive,&digest,"p","owner").is_err(),"{invalid}");
        assert!(!archive.join("COMPLETE.v1").exists());
        assert_eq!(fs::read(archive.join("original.sqlite3")).unwrap(),raw);
        assert_eq!(fs::read(&src).unwrap(),raw);
    }
}

#[test]
fn only_scoped_review_operations_and_historical_native_leads_are_linked() {
    let lead = "INSERT INTO slp_role_actors(actor_id,project_id,mission_id,role,ordinal,generation,revoked)
                    VALUES('native-lead','p','m','Lead',1,2,1);
                UPDATE slp_operations SET stable_owner_id='native-lead' WHERE operation_id='r-old';";
    for (setup, adjustment, valid) in [
        (
            "",
            "UPDATE slp_operations SET stable_owner_id='foreign'",
            false,
        ),
        ("", "UPDATE slp_operations SET project_id='P'", false),
        ("", "UPDATE slp_operations SET mission_id='M'", false),
        (
            "",
            "UPDATE slp_operations SET action='slp.review.record'",
            false,
        ),
        (
            "",
            "DELETE FROM slp_operations WHERE operation_id='r-current'",
            false,
        ),
        ("", "DROP TABLE slp_role_actors", true),
        (lead, "", true),
        (lead, "UPDATE slp_role_actors SET role='Engineer'", false),
        (lead, "UPDATE slp_role_actors SET project_id='P'", false),
        (lead, "UPDATE slp_role_actors SET mission_id='M'", false),
        (lead, "DROP TABLE slp_role_actors", false),
    ] {
        let root = tempdir().unwrap();
        let (src, digest) = snapshot(root.path(), true, &format!("{setup}{adjustment}"));
        let raw = fs::read(&src).unwrap();
        let archive = root.path().join("archive");
        let result = migrate(&src, &archive, &digest, "p", "owner");
        assert_eq!(result.is_ok(), valid, "{setup}{adjustment}");
        assert_eq!(archive.join("COMPLETE.v1").exists(), valid);
        assert_eq!(archive.join("history.v1.json").exists(), valid);
        if let Ok(index) = result {
            let body = serde_json::to_string(&index).unwrap();
            assert!(body.contains("r-old"));
            assert!(!body.contains("native-lead"));
        }
        assert_eq!(fs::read(&src).unwrap(), raw);
        assert_eq!(fs::read(archive.join("original.sqlite3")).unwrap(), raw);
    }
}

#[test]
fn partial_legacy_export_keeps_counts_without_exposing_unscoped_operation_ids() {
    let root = tempdir().unwrap();
    let (src, digest) = snapshot(root.path(), true, "DROP TABLE slp_operations");
    let h = migrate(&src, &root.path().join("archive"), &digest, "p", "owner").unwrap();
    let t = &h.missions[0].tasks[0];
    assert_eq!(t.consumed_review_rounds, Some(6));
    assert_eq!(
        (t.review_decisions, t.accepted_attempts),
        (Some(2), Some(1))
    );
    let attempts = t.attempt_history.as_ref().unwrap();
    assert_eq!(attempts.len(), 2);
    assert!(attempts
        .iter()
        .all(|a| a.review.as_ref().unwrap().review_id.is_none()));
}
