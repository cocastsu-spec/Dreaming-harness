//! Trusted local-planning Service baseline. No router, HTTP, auth flow,
//! worker attach, provider launch, private SQL, schema or product changes.
//! This is full historical Workspace readback, NOT paging, native Mission
//! throughput, 10k worker launches, receipt table counts, or RAM proof.
use dreaming_server::service::Service;
use dreaming_slp::sha256;
use dreaming_store::{Error, Store, PLANNING_PENDING};
use dreaming_ui_contract::{Command, MissionRow, Workspace};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const OWNER: &str = "local-owner";
const MAX_N: usize = 10_000;
const OBJECTIVE_BYTES: usize = 128;
const MAX_ENVELOPE: usize = 1024;
const MAX_INPUT_BYTES: usize = 40 * 1024 * 1024;
const MAX_WORKSPACE_BYTES: usize = 32 * 1024 * 1024;
const MAX_REENCODED_STATE_BYTES: usize = 32 * 1024 * 1024;
const MAX_STABLE_DISK_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ELAPSED: Duration = Duration::from_secs(180);
const NATIVE_KIND: &str = "native.slp.step.v1";

fn request(i: usize) -> String {
    format!("planning-start-{i:05}")
}

fn objective(i: usize) -> String {
    let prefix = format!("Synthetic local planning objective {i:05}: ");
    assert!(prefix.is_ascii() && prefix.len() <= OBJECTIVE_BYTES);
    format!("{prefix}{}", "x".repeat(OBJECTIVE_BYTES-prefix.len()))
}

fn start_command(project_id: &str, current_revision: u64, i: usize) -> Command {
    Command {
        request_id: request(i),
        action: "start".into(),
        project_id: project_id.into(),
        expected_revision: Some(current_revision),
        mission_id: None,
        generation: None,
        payload: json!({"objective":objective(i),"profileId":"local-planning","profileVersion":1}),
    }
}

fn mission_id(cmd: &Command) -> String {
    sha256(&serde_json::to_vec(&(&cmd.project_id,&cmd.request_id)).unwrap())
}

fn intent_id(id: &str) -> String {
    // Exact pinned Mission::key input for the initial local planning intent.
    // This identifies the pending domain intent, not a physical Store row.
    sha256(&serde_json::to_vec(&(id,1_u64,1_u64,"lead.plan")).unwrap())
}

fn assert_planning_row(row: &MissionRow, cmd: &Command, id: &str, lead: &str) {
    assert_eq!(row.id,id);
    assert_eq!(row.objective,cmd.payload["objective"].as_str().unwrap());
    assert_eq!(row.lead,lead);
    assert_eq!(row.status,"planning");
    assert_eq!(row.generation,1);
    assert_eq!(row.revision,1);
    assert!(row.tasks.is_empty() && row.reviews.is_empty());
    assert!(row.execution.is_none(),"local planning has no native execution");
    let pin = row.lead_profile.as_ref().expect("exact saved planning profile");
    assert_eq!(pin.profile_id,"local-planning");
    assert_eq!(pin.profile_version,1);
    assert_eq!(pin.runtime,"planning");
    assert_eq!(pin.provider,"local");
    assert_eq!(pin.model,"unavailable");
    assert!(pin.manifest_digest.starts_with("sha256:") && pin.current);
}

// Count actual serde bytes without retaining another full serialized buffer.
// This limits serialization output in the fixture; the real Service has
// already allocated its Workspace or decoded its Store state by this point.
struct Counter {
    bytes: usize,
    cap: usize,
    blocked: bool,
}
impl Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let next = self.bytes.checked_add(bytes.len());
        if next.is_none_or(|n| n > self.cap) {
            self.blocked = true;
            return Err(io::Error::new(io::ErrorKind::Other,"fixture JSON byte cap"));
        }
        self.bytes = next.unwrap();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[derive(Default)]
struct Timings {
    seed_command: Duration,
    standalone_view: Duration,
    service_open: Duration,
    service_reopen: Duration,
    duplicate_command: Duration,
    changed_conflict: Duration,
    stored_read: Duration,
}

struct Meter {
    n: usize,
    start: Instant,
    accepted: usize,
    duplicates: usize,
    changed_conflicts: usize,
    input_json_bytes: usize,
    max_workspace_json_bytes: usize,
    last_workspace_json_bytes: usize,
    max_reencoded_state_bytes: usize,
    last_reencoded_state_bytes: usize,
    stable_disk_peak_bytes: u64,
    time: Timings,
}

impl Meter {
    fn new(n: usize) -> Self {
        assert!(n <= MAX_N && n > 0);
        // Seed + exact replay + changed replay, and up to two scope controls.
        if (3*n+2).checked_mul(MAX_ENVELOPE).unwrap() > MAX_INPUT_BYTES {
            panic!("BLOCKED requested={n} accepted=0 command-envelope budget");
        }
        Self { n, start:Instant::now(), accepted:0, duplicates:0, changed_conflicts:0,
            input_json_bytes:0, max_workspace_json_bytes:0, last_workspace_json_bytes:0,
            max_reencoded_state_bytes:0, last_reencoded_state_bytes:0, stable_disk_peak_bytes:0, time:Timings::default() }
    }
    fn blocked(&self, phase: &str, reason: &str) -> ! {
        panic!("BLOCKED requested={} phase={} accepted={} duplicates={} conflicts={} attempted_command_json_bytes={} workspace_peak_json_bytes={} state_peak_reencoded_json_bytes={} stable_disk_peak_bytes={} elapsed_ms={} reason={}",
            self.n,phase,self.accepted,self.duplicates,self.changed_conflicts,self.input_json_bytes,self.max_workspace_json_bytes,
            self.max_reencoded_state_bytes,self.stable_disk_peak_bytes,self.start.elapsed().as_millis(),reason);
    }
    fn deadline(&self, phase: &str) {
        // These are checks around synchronous calls, not an interrupt of a
        // hung SQLite/Service operation. Qualified runner also uses a strict
        // outside test timeout (manifest). A killed in-flight outcome is unknown.
        if self.start.elapsed() >= MAX_ELAPSED {
            self.blocked(phase,"elapsed budget");
        }
    }
    fn count<T: Serialize>(&self, value: &T, cap: usize, phase: &str) -> usize {
        let mut counter = Counter { bytes:0,cap,blocked:false };
        if let Err(e) = serde_json::to_writer(&mut counter,value) {
            if counter.blocked {
                self.blocked(phase,"serialized JSON exceeds byte cap");
            }
            panic!("fixture serialization error: {e}");
        }
        counter.bytes
    }
    fn admit_envelope(&mut self, command: &Command) {
        // Hard bounded test-generated input, BEFORE real Service mutation.
        let size = self.count(command,MAX_ENVELOPE,"command-input");
        self.input_json_bytes = self.input_json_bytes.checked_add(size).unwrap();
        if self.input_json_bytes > MAX_INPUT_BYTES { self.blocked("command-input","input byte budget"); }
    }
    fn workspace(&mut self, ws: &Workspace, phase: &str) {
        let bytes = self.count(ws,MAX_WORKSPACE_BYTES,phase);
        self.last_workspace_json_bytes = bytes;
        self.max_workspace_json_bytes = self.max_workspace_json_bytes.max(bytes);
        self.deadline(phase);
    }
    fn stored(&mut self, value: &Value, phase: &str) {
        // Public Store::read<Value>, then re-encoded. Not the raw SQLite BLOB!
        let bytes = self.count(value,MAX_REENCODED_STATE_BYTES,phase);
        self.last_reencoded_state_bytes = bytes;
        self.max_reencoded_state_bytes = self.max_reencoded_state_bytes.max(bytes);
        self.deadline(phase);
    }
    fn checkpoint(&mut self, data: &Path, phase: &str) {
        // Stable direct Store-file metadata only. No peak WAL/journal or
        // filesystem quota claim. A too-large sample blocks, not a tiny PASS.
        let mut disk = 0_u64;
        if data.exists() {
            for entry in fs::read_dir(data).unwrap() {
                let meta = entry.unwrap().path().symlink_metadata().unwrap();
                assert!(meta.is_file(),"unexpected fixture Store entry");
                disk = disk.checked_add(meta.len()).unwrap();
            }
        }
        self.stable_disk_peak_bytes = self.stable_disk_peak_bytes.max(disk);
        if disk > MAX_STABLE_DISK_BYTES { self.blocked(phase,"stable disk sample budget"); }
        eprintln!("PROGRESS requested={} phase={} accepted={} duplicates={} conflicts={} attempted_command_json_bytes={} last_workspace_json_bytes={} workspace_peak_json_bytes={} state_peak_reencoded_json_bytes={} stable_disk_bytes={} elapsed_ms={}",
            self.n,phase,self.accepted,self.duplicates,self.changed_conflicts,self.input_json_bytes,self.last_workspace_json_bytes,
            self.max_workspace_json_bytes,self.max_reencoded_state_bytes,disk,self.start.elapsed().as_millis());
        self.deadline(phase);
    }
}

struct Fixture {
    project: PathBuf,
    data: PathBuf,
    project_id: String,
    commands: Vec<Command>, // bounded exact accepted envelope journal, O(N)
    bindings: Vec<(String,String)>, // small cached expected mission/lead IDs
    lead_pin_digest: Option<String>,
    seeded_workspace_digest: Option<String>, // scalar for entire capped typed Workspace
    meter: Meter,
}

fn isolated_precondition() {
    // Do not read actual provider executable paths. Qualified runner must
    // unset these pins in the fixture process; this test never modifies env.
    for key in ["DREAMING_CODEX_BIN","DREAMING_CLAUDE_BIN","DREAMING_COCKPIT_GRANT",
                "DREAMING_PEER_BIN","DREAMING_TERMINAL_BIN"] {
        assert!(std::env::var_os(key).is_none(),"BLOCKED: use an isolated planning-only fixture runner");
    }
}

impl Fixture {
    fn new(root: &Path, n: usize) -> Self {
        let project = root.join("project");
        let data = root.join("data");
        fs::create_dir_all(&project).unwrap();
        Self { project:project.canonicalize().unwrap(),data,project_id:String::new(),
            commands:Vec::with_capacity(n),bindings:Vec::with_capacity(n),lead_pin_digest:None,
            seeded_workspace_digest:None,meter:Meter::new(n) }
    }

    fn open(&mut self, reopening: bool) -> Service {
        self.meter.deadline("service-open");
        let start = Instant::now();
        let service = Service::open(&self.data,&self.project).unwrap();
        let elapsed = start.elapsed();
        if reopening { self.meter.time.service_reopen += elapsed; }
        else { self.meter.time.service_open += elapsed; }
        self.meter.deadline("service-open");
        service
    }

    fn view(&mut self, service: &Service, phase: &str) -> Workspace {
        self.meter.deadline(phase);
        let start = Instant::now();
        let ws = service.view().unwrap();
        self.meter.time.standalone_view += start.elapsed();
        self.meter.workspace(&ws,phase);
        ws
    }

    fn check_full(&self, ws: &Workspace) {
        assert_eq!(ws.project_id,self.project_id);
        assert_eq!(Path::new(&ws.project_path),self.project.as_path());
        assert_eq!(ws.revision,self.commands.len() as u64);
        assert_eq!(ws.missions.len(),self.commands.len());
        assert_eq!(self.bindings.len(),self.commands.len());
        // Newest-first projection. Exact ordered rows matched to the small
        // cached identities (uniqueness verified once after seed), not prior Workspace.
        for ((row,cmd),(id,lead)) in ws.missions.iter().zip(self.commands.iter().rev()).zip(self.bindings.iter().rev()) {
            assert_planning_row(row,cmd,id,lead);
            assert_eq!(Some(&row.lead_profile.as_ref().unwrap().manifest_digest),self.lead_pin_digest.as_ref());
        }
    }

    // Call only on a previously counted/capped full Workspace. Serialize every
    // typed field, including profiles/capabilities/router/supervisor/notice.
    // No normalization or exclusion of possibly changed fields. This isolated
    // planning fixture has no attached router/provider/supervisor or clocked
    // observation; an unexpected difference is a test failure, not a new digest.
    fn check_seeded(&self, ws: &Workspace) {
        self.check_full(ws);
        let expected = self.seeded_workspace_digest.as_deref().expect("seeded full Workspace digest");
        assert_eq!(sha256(&serde_json::to_vec(ws).unwrap()),expected);
    }

    fn seed(&mut self, service: &mut Service) {
        let first = self.view(service,"initial-view");
        assert_eq!(first.revision,0);
        assert!(first.missions.is_empty());
        assert_eq!(Path::new(&first.project_path),self.project.as_path());
        assert_eq!(first.project_id,sha256(first.project_path.as_bytes()));
        let pin = first.profiles.iter().find(|p| p.id == "local-planning" && p.version == 1).unwrap();
        assert_eq!(pin.eligibility.as_ref().unwrap().runtime,"planning");
        self.project_id = first.project_id.clone();
        let mut revision = first.revision;
        drop(first); // Don't retain the growing old Workspace while commanding.
        self.meter.checkpoint(&self.data,"seed-empty");
        for i in 0..self.meter.n {
            self.meter.deadline("seed-start");
            // The expectedRevision is from the actual last accepted view,
            // not a guessed counter issued to Service.
            let cmd = start_command(&self.project_id,revision,i);
            self.meter.admit_envelope(&cmd);
            let start = Instant::now();
            let next = match service.command(cmd.clone()) {
                Ok(next) => next,
                Err(_) => self.meter.blocked("seed-command",
                    "Service command/readback failed; in-flight outcome unknown until genuine reopen (no retry)"),
            };
            self.meter.time.seed_command += start.elapsed(); // mutation + full view
            assert_eq!(next.revision,revision+1);
            assert_eq!(next.project_id,self.project_id);
            assert_eq!(next.missions.len(),i+1);
            let id = mission_id(&cmd);
            let lead = format!("lead:{id}");
            assert_planning_row(&next.missions[0],&cmd,&id,&lead);
            self.bindings.push((id,lead));
            let digest = &next.missions[0].lead_profile.as_ref().unwrap().manifest_digest;
            if let Some(original) = &self.lead_pin_digest {
                assert_eq!(digest,original);
            } else {
                self.lead_pin_digest = Some(digest.clone());
            }
            self.commands.push(cmd);
            self.meter.accepted += 1; // confirmed by actual accepted full view
            revision = next.revision;
            self.meter.workspace(&next,"seed-return");
            if i+1==self.meter.n {
                // Final accepted command's entire typed Workspace, counted
                // before hashing; transient serialized buffer is dropped here.
                self.seeded_workspace_digest = Some(sha256(&serde_json::to_vec(&next).unwrap()));
            }
            drop(next);
            // Report last confirmed counts before a possible external timeout.
            if (i+1)%64==0 || i+1==self.meter.n {
                self.meter.checkpoint(&self.data,"seed-progress");
            }
        }
        assert_eq!(self.bindings.iter().map(|(id,_)| id).collect::<BTreeSet<_>>().len(),self.commands.len());
        let final_ws = self.view(service,"seeded-standalone-view");
        self.check_seeded(&final_ws); // stable seeded readback matches final accepted command
        drop(final_ws);
        assert_eq!(self.meter.accepted,self.meter.n);
        self.meter.checkpoint(&self.data,"seed-complete");
    }

    // Only public read APIs after releasing the previous Service owner lease.
    // Neither direct Store mutations nor private SQL are used by this fixture.
    fn durable(&mut self, phase: &str) -> String {
        self.meter.deadline(phase);
        let store = Store::open(&self.data,&self.project_id,OWNER).unwrap();
        let start = Instant::now();
        let snap = store.read::<Value>().unwrap();
        self.meter.time.stored_read += start.elapsed();
        assert_eq!(snap.revision,self.commands.len() as u64);
        let missions = snap.state["missions"].as_array().unwrap();
        assert_eq!(missions.len(),self.commands.len());
        assert!(snap.state.get("executions").is_none_or(|v| v.as_object().is_some_and(|m| m.is_empty())));
        // Durable insertion order is oldest-first. Pending domain key is
        // verified for every exact original accepted command; no hidden
        // effect-row count or physical receipt contents are inferred.
        for (m,cmd) in missions.iter().zip(&self.commands) {
            self.meter.deadline(phase);
            let id = mission_id(cmd);
            assert_eq!(m["id"],id);
            assert_eq!(m["objective"],cmd.payload["objective"]);
            assert_eq!(m["lead"],format!("lead:{id}"));
            assert_eq!(m["status"],"planning");
            assert_eq!(m["generation"],1);
            assert_eq!(m["revision"],1);
            assert_eq!(m["concurrency"],1);
            assert_eq!(m["lead_manifest"]["profile_id"],"local-planning");
            assert_eq!(m["lead_manifest"]["profile_version"],1);
            assert_eq!(m["lead_manifest"]["manifest_digest"],self.lead_pin_digest.as_deref().unwrap());
            assert!(m.get("native_lead").is_none());
            assert!(m["tasks"].as_object().unwrap().is_empty());
            assert_eq!(m["pending"],json!({"":intent_id(&id)}));
            // No claim/uncertain observation; this is not a quiet or an empty
            // queue proof. Planning marker is intentionally undispatchable.
            assert!(store.outstanding(&id).unwrap().is_empty());
            assert!(!store.fresh_request(OWNER,&cmd.request_id,snap.revision).unwrap());
        }
        assert!(store.fresh_request(OWNER,"unused-key",snap.revision).unwrap());
        assert!(!store.fresh_request(OWNER,"unused-key",0).unwrap());
        assert!(store.next_queued(PLANNING_PENDING).unwrap().is_none());
        assert!(store.next_queued(NATIVE_KIND).unwrap().is_none());
        self.meter.stored(&snap.state,phase);
        // Exact re-encoded JSON digest after count cap; transient buffer is
        // dropped outside measured read; retain no large decoded state.
        let digest = sha256(&serde_json::to_vec(&snap.state).unwrap());
        drop(snap);
        drop(store);
        self.meter.checkpoint(&self.data,phase);
        digest
    }

    fn replay_all(&mut self, service: &mut Service) {
        let current = self.view(service,"replay-standalone-view");
        self.check_seeded(&current); // including every top-level field after reopen
        let current_revision = current.revision;
        let scope_mission = current.missions[0].id.clone();
        drop(current); // retain only the original seed digest and these scalars
        for i in 0..self.commands.len() {
            self.meter.deadline("duplicate-original");
            let original = self.commands[i].clone();
            assert_eq!(original.expected_revision,Some(i as u64)); // exact old witness
            self.meter.admit_envelope(&original);
            let start = Instant::now();
            let duplicate = service.command(original.clone()).unwrap();
            self.meter.time.duplicate_command += start.elapsed();
            assert_eq!(duplicate.project_id,self.project_id);
            assert_eq!(duplicate.revision,current_revision);
            self.meter.duplicates += 1;
            self.meter.workspace(&duplicate,"duplicate-return");
            self.check_seeded(&duplicate);
            drop(duplicate);

            let mut changed = original;
            changed.payload["objective"] = json!("Changed synthetic objective");
            self.meter.admit_envelope(&changed);
            let start = Instant::now();
            let rejected = service.command(changed);
            self.meter.time.changed_conflict += start.elapsed();
            assert!(matches!(rejected,Err(Error::Conflict)));
            self.meter.changed_conflicts += 1;
            self.meter.deadline("changed-conflict");
            if (i+1)%64==0 || i+1==self.commands.len() {
                self.meter.checkpoint(&self.data,"replay-progress");
            }
        }
        let after = self.view(service,"after-all-replays");
        assert_eq!(after.revision,current_revision);
        self.check_seeded(&after);
        drop(after);
        assert_eq!(self.meter.duplicates,self.commands.len());
        assert_eq!(self.meter.changed_conflicts,self.commands.len());

        let mut bad_scope = start_command(&self.project_id,current_revision,self.commands.len());
        bad_scope.mission_id = Some(scope_mission);
        self.meter.admit_envelope(&bad_scope);
        assert!(matches!(service.command(bad_scope),Err(Error::Conflict)));
        let stable = self.view(service,"scope-conflict-view");
        assert_eq!(stable.revision,current_revision);
        self.check_seeded(&stable);
    }

    fn summary(&self) {
        let m=&self.meter; let t=&m.time;
        println!("WORKSPACE_BASELINE requested={} accepted={} duplicate_original={} changed_conflicts={} expected_owner_command_receipts={} attempted_command_json_bytes={} last_workspace_json_bytes={} workspace_peak_json_bytes={} last_reencoded_state_json_bytes={} state_peak_reencoded_json_bytes={} stable_disk_peak_bytes={} service_open_ns={} seed_command_and_view_ns={} standalone_view_ns={} service_reopen_ns={} duplicate_command_and_view_ns={} changed_conflict_ns={} public_store_read_ns={} elapsed_ms={}",
            m.n,m.accepted,m.duplicates,m.changed_conflicts,m.accepted,m.input_json_bytes,m.last_workspace_json_bytes,m.max_workspace_json_bytes,
            m.last_reencoded_state_bytes,m.max_reencoded_state_bytes,m.stable_disk_peak_bytes,t.service_open.as_nanos(),t.seed_command.as_nanos(),t.standalone_view.as_nanos(),
            t.service_reopen.as_nanos(),t.duplicate_command.as_nanos(),t.changed_conflict.as_nanos(),t.stored_read.as_nanos(),m.start.elapsed().as_millis());
    }
}

fn baseline(n: usize) {
    isolated_precondition();
    let dir = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::new(dir.path(),n);
    let mut service = fixture.open(false);
    fixture.seed(&mut service);
    drop(service);
    let before = fixture.durable("before-service-reopen");
    let mut service = fixture.open(true);
    fixture.replay_all(&mut service);
    drop(service);
    let after = fixture.durable("after-replay-durable");
    assert_eq!(after,before);
    fixture.meter.checkpoint(&fixture.data,"complete");
    fixture.summary();
}

#[test]
fn workspace_readback_100() { baseline(100); }

#[test]
fn workspace_readback_1000() { baseline(1_000); }

#[test]
fn workspace_readback_10000() { baseline(10_000); }

// Separate roots, deliberately skewed 100 vs 3. Overlapping request keys
// are valid only in each root's own project envelope. Not multi-owner in a
// single Service and not an authentication/route test.
#[test]
fn workspace_readback_two_project_scope() {
    isolated_precondition();
    let dir = tempfile::tempdir().unwrap();
    let mut a = Fixture::new(&dir.path().join("a"),100);
    let mut b = Fixture::new(&dir.path().join("b"),3);
    let mut owner_a = a.open(false);
    let mut owner_b = b.open(false);
    a.seed(&mut owner_a);
    b.seed(&mut owner_b);
    assert_ne!(a.project_id,b.project_id);
    for (ca,cb) in a.commands.iter().zip(&b.commands) {
        assert_eq!(ca.request_id,cb.request_id);
        assert_eq!(ca.payload,cb.payload);
        assert_ne!(mission_id(ca),mission_id(cb));
    }

    // Actual trusted Service command rejects wrong project before touching
    // a local receipt. Both stores remain at their own exact projections.
    a.meter.admit_envelope(&b.commands[0]);
    b.meter.admit_envelope(&a.commands[0]);
    assert!(matches!(owner_a.command(b.commands[0].clone()),Err(Error::Rejected("wrong project"))));
    assert!(matches!(owner_b.command(a.commands[0].clone()),Err(Error::Rejected("wrong project"))));
    let view_a = a.view(&owner_a,"isolation-a");
    a.check_seeded(&view_a);
    drop(view_a);
    let view_b = b.view(&owner_b,"isolation-b");
    b.check_seeded(&view_b);
    drop(view_b);
    drop(owner_a);
    drop(owner_b);
    let before_a = a.durable("isolation-before-reopen-a");
    let before_b = b.durable("isolation-before-reopen-b");
    // Wrong project cannot re-open the other's data root via normal Service.
    assert!(matches!(Service::open(&a.data,&b.project),Err(Error::Invalid)));
    assert!(matches!(Service::open(&b.data,&a.project),Err(Error::Invalid)));

    let mut owner_a = a.open(true);
    let mut owner_b = b.open(true);
    a.replay_all(&mut owner_a);
    let view_b = b.view(&owner_b,"a-replay-does-not-alter-b");
    b.check_seeded(&view_b);
    drop(view_b);
    b.replay_all(&mut owner_b);
    let view_a = a.view(&owner_a,"b-replay-does-not-alter-a");
    a.check_seeded(&view_a);
    drop(view_a);
    drop(owner_a);
    drop(owner_b);
    assert_eq!(a.durable("isolation-after-replay-a"),before_a);
    assert_eq!(b.durable("isolation-after-replay-b"),before_b);
    a.meter.checkpoint(&a.data,"isolation-complete-a");
    b.meter.checkpoint(&b.data,"isolation-complete-b");
    a.summary();
    b.summary();
}
