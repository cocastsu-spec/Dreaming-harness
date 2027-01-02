//! Private Linux renderer qualification only. Real Embedded/Store; fixed
//! disposable projects and synthetic durable owner history. No listener,
//! credential export, provider process, user path or general IPC is exposed.
#[cfg(feature = "desktop")]
mod fixture {
    use axum::http::{header, Request};
    use dreaming_providers::{process::DirectTip, Mailbox};
    use dreaming_server::{embedded::{Embedded, ORIGIN, WINDOW}, service::Service};
    use dreaming_store::Store;
    use dreaming_ui_contract::{agent_enrollment, agent_memory, project_notes};
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{collections::BTreeSet, fs, io::{self, BufRead, Read, Write}, path::{Path, PathBuf}};
    const KNOWLEDGE: &str = "/api/v1/project-knowledge";
    const ARCHIVE: &str = "/api/v1/chat/archive";
    const MAX_FRAME: u64 = 128 * 1024;
    const MAX_OUTPUT: usize = 2 * 1024 * 1024;
    const CANARY: &[u8] = b"SYNTHETIC_ENROLLMENT_PROJECT_UNCHANGED\n";
    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    #[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "snake_case")]
    enum Selection { Home, A, B }
    impl Selection {
        fn index(self) -> usize { match self { Self::Home=>0,Self::A=>1,Self::B=>2 } }
        fn name(self) -> &'static str { match self { Self::Home=>"home",Self::A=>"a",Self::B=>"b" } }
    }
    #[derive(Deserialize)]
    #[serde(tag="op",rename_all="snake_case",deny_unknown_fields)]
    enum Input {
        Request { method:String,path:String,headers:Vec<(String,String)>,body:String },
        Select { project:Selection },
        Restart,
        AdvanceFixedTurn,
        DenyNext,
        DenyMemoryNext,
    }

    // Explicit complete persisted shape of the existing native test seed
    // (`native/agent_enrollment.rs::enrollment_fixture_history`), with two
    // independently witnessed ordinary rows. IDs distinct across projects.
    // These are seeded synthetic completions, NOT evidence of provider runs.
    fn seed(which:Selection) -> Value {
        let (thread,turn,other,other_turn) = match which {
            Selection::Home=>('1','2','3','4'), Selection::A=>('a','b','c','d'), Selection::B=>('5','6','7','8')
        };
        let first=thread.to_string().repeat(64); let second=other.to_string().repeat(64);
        let row=|id:&str,turn:char,title:&str,session:&str,provider_turn:&str,epoch:u32| {
            json!({"mode":"read-only","profile":null,"id":id,"provider":"codex","title":title,
                "titleRevision":0,"pinned":false,"pinRevision":0,"archived":false,"archiveRevision":epoch,
                "turnId":turn.to_string().repeat(64),"status":"completed","stopping":false,
                "session":session,"directTip":DirectTip::observed(session,provider_turn).unwrap(),
                "messages":[{"role":"user","text":"SYNTHETIC_OWNER_PROMPT","at_ms":1},
                    {"role":"assistant","text":"SYNTHETIC_OWNER_ANSWER","at_ms":2}],
                "approval":null,"usage":null,"startModel":null,"model":null,"effort":null,
                "supervisorFor":null,"cockpitPin":null})
        };
        json!({"threads":[
                row(&first,turn,"Enrollment fixture first","fixture-private-first-session","fixture-private-old-turn",4),
                row(&second,other_turn,"Enrollment fixture other","fixture-private-other-session","fixture-private-other-turn",8)],
            "pin_sequence":0,"relay":{"supervisors":[],"mailbox":Mailbox::default(),"exchanges":[]},
            "receipts":{"fixture-owner-first":dreaming_slp::sha256(b"fixture owner first"),
                "fixture-owner-other":dreaming_slp::sha256(b"fixture owner other")},
            "selections":{"fixture-owner-first":first,"fixture-owner-other":second}})
    }

    // Only the named later-settled fixture stage: same enrolled first thread,
    // same historical archive epoch, new current turn/tip and one additional
    // owner receipt+user row. Written only after the old real host drops.
    fn advance(history:&Value)->Result<Value> {
        if history!=&seed(Selection::A) { return Err("unexpected source for fixed later turn".into()); }
        let mut next=history.clone();
        let row=&mut next["threads"][0];
        row["turnId"]=json!("e".repeat(64));
        row["directTip"]=json!(DirectTip::observed("fixture-private-first-session","fixture-private-later-turn").unwrap());
        row["messages"].as_array_mut().ok_or("fixture rows")?.extend([
            json!({"role":"user","text":"SYNTHETIC_LATER_OWNER_PROMPT","at_ms":3}),
            json!({"role":"assistant","text":"SYNTHETIC_LATER_OWNER_ANSWER","at_ms":4})]);
        next["receipts"]["fixture-owner-later"]=json!(dreaming_slp::sha256(b"fixture owner later"));
        next["selections"]["fixture-owner-later"]=json!("a".repeat(64));
        Ok(next)
    }

    struct Project { directory:PathBuf,data:PathBuf,physical:same_file::Handle,id:String,
        workspace:(u64,Value),expected:Value }
    impl Project {
        fn init(root:&Path,which:Selection)->Result<Self> {
            let parent=root.join(which.name()); fs::create_dir(&parent)?;
            let directory=parent.join("project"); let data=parent.join("data");
            fs::create_dir(&directory)?; fs::write(directory.join("canary.txt"),CANARY)?;
            let directory=directory.canonicalize()?; let physical=same_file::Handle::from_path(&directory)?;
            let service=Service::open(&data,&directory)?; let id=service.view()?.project_id; drop(service);
            let data=data.canonicalize()?; let expected=seed(which);
            let mut store=Store::open(&data,&id,"local-owner")?;
            store.chat_write(&expected)?;
            let snapshot=store.read::<Value>()?; let workspace=(snapshot.revision,snapshot.state);
            drop(store);
            let p=Self{directory,data,physical,id,workspace,expected}; p.check()?; Ok(p)
        }
        fn check(&self)->Result<()> {
            if self.directory.canonicalize()?!=self.directory || same_file::Handle::from_path(&self.directory)?!=self.physical
                || fs::read(self.directory.join("canary.txt"))?!=CANARY || fs::read_dir(&self.directory)?.count()!=1 {
                return Err("fixture physical object or project files changed".into());
            }
            let store=Store::open(&self.data,&self.id,"local-owner")?;
            let workspace=store.read::<Value>()?;
            if (workspace.revision,workspace.state)!=self.workspace || store.chat_read::<Value>()?!=self.expected
                // A bounded eligible native SLP queued-head hint only;
                // not an inventory of planning, claimed or uncertain effects.
                || store.next_queued("native.slp.step.v1")?.is_some() {
                return Err("unexpected unrelated workspace/chat or eligible native SLP head".into());
            }
            Ok(())
        }
        fn open(&self,which:Selection,memory_mode:bool)->Result<Embedded> {
            self.check()?; let service=Service::open(&self.data,&self.directory)?;
            if service.view()?.project_id!=self.id {return Err("fixture project mismatch".into());}
            let app=Embedded::new(service,[b"fixture has no static bytes";5])?;
            let app=if which==Selection::Home {app} else {app.with_local_status().with_project_notes().with_agent_enrollment()};
            // The old no-argument C1 qualification never opts in to memory.
            // Only the named mode on an explicitly selected external fixture.
            let app=if memory_mode && which!=Selection::Home {app.with_agent_memory()} else {app};
            if !app.matches_project(&self.physical) {return Err("fixture physical selection".into());}
            Ok(app)
        }
        async fn guard_unrelated(&self,app:&Embedded,which:Selection)->Result<()> {
            if !app.can_rebind() {return Err("unexpected fixture active state".into());}
            let rule=app.owner_rule()?;
            if rule.text.is_some() || rule.enabled {return Err("unexpected owner rule".into());}
            // Independent fixture-only exact read of an empty Notes ledger
            // before each host is dropped. It does not grant or save notes,
            // and is never injected as a renderer response or enrollment.
            if which!=Selection::Home {
                let body=json!({"operation":"list","projectId":self.id,"expectedRevision":self.workspace.0.to_string()});
                let read=app.handle(WINDOW,Request::post(format!("dreaming://localhost{}",project_notes::ROUTE))
                    .header("x-dreaming-view","workspace").header(header::ORIGIN,ORIGIN)
                    .header(header::CONTENT_TYPE,"application/json").body(serde_json::to_vec(&body)?)?).await;
                let result:project_notes::Reply=serde_json::from_slice(read.body())?;
                if read.status().as_u16()!=200 {return Err("fixture Notes read".into());}
                match result {
                    project_notes::Reply::List{project_id,revision,note_revision,ticket,notes}
                        if project_id==self.id && revision==self.workspace.0.to_string() && note_revision=="0"
                            && project_notes::valid_ticket(&ticket) && notes.is_empty()=>(),
                    _=>return Err("unexpected Notes mutation".into())
                }
            }
            Ok(())
        }
        fn later(&mut self)->Result<()> {
            self.check()?;
            let next=advance(&self.expected)?;
            let mut store=Store::open(&self.data,&self.id,"local-owner")?;
            store.chat_write(&next)?; drop(store); self.expected=next; self.check()
        }
        fn archive_expected(&mut self,raw:&str,result:&Value)->Result<()> {
            let q:Value=serde_json::from_str(raw)?;
            let row=&mut self.expected["threads"][0];
            let old=row["archiveRevision"].as_u64().ok_or("archive revision")?;
            let archived=row["archived"].as_bool().ok_or("archive flag")?;
            // Only the two user-visible changes for the first A row with
            // exact current turn, title/pin revision and archive witness.
            if !matches!(old,4|5) || q!=json!({"projectId":self.id,"threadId":row["id"],"turnId":row["turnId"],
                  "titleRevision":0,"pinRevision":0,"archiveRevision":old,"archived":!archived})
                || *result!=json!({"projectId":self.id,"threadId":row["id"],"turnId":row["turnId"],
                    "titleRevision":0,"pinRevision":0,"archiveRevision":old+1,"archived":!archived}) {
                return Err("unexpected archive receipt".into());
            }
            row["archiveRevision"]=json!(old+1); row["archived"]=json!(!archived); Ok(())
        }
    }

    fn allowed(method:&str,path:&str,memory_mode:bool)->bool {
        matches!((method,path),("GET","/api/v1/workspace"|"/api/v1/chat"|"/api/v1/local-appearance")
            |("POST",agent_enrollment::ROUTE|project_notes::ROUTE|KNOWLEDGE|ARCHIVE))
            || (memory_mode && method=="POST" && path==agent_memory::ROUTE)
    }
    // Mirror only the existing finite prefix wire admission for the
    // fixture header allowlist. The real Embedded parser still rechecks it.
    fn prefix(value:&str)->bool {
        let digest=|s:&str|s.strip_prefix("sha256:").is_some_and(|h|h.len()==64 && h.bytes().all(|b|b.is_ascii_hexdigit()));
        value.len()<=80 && (value=="v1" || digest(value) || value.strip_prefix("v2:")
            .and_then(|s|s.split_once(':')).is_some_and(|(slot,key)|slot.parse::<u16>().is_ok_and(|n|slot==n.to_string()) && digest(key)))
    }
    // This test-only route admits exactly the finite synthetic owner text
    // used by the new driver. It never reads a real project or arbitrary
    // owner data and does not manufacture any successful response.
    fn synthetic_statement(body:&str)->bool {
        body=="🧪".repeat(1024)
            || body==format!("{}-A","p".repeat(256))
            || body==format!("{}-B","p".repeat(256))
            || body=="same-thread later owner statement 🧪"
            || body=="lost reply owner statement 🧪"
    }
    async fn dispatch(app:&Embedded,method:String,path:String,headers:Vec<(String,String)>,body:String,deny:bool,memory_mode:bool)->Result<Value> {
        let mut names=BTreeSet::new();
        let is_memory=method=="POST" && path==agent_memory::ROUTE;
        let bound=if memory_mode && is_memory {agent_memory::MAX_REQUEST_BYTES} else {agent_enrollment::MAX_REQUEST_BYTES};
        if !allowed(&method,&path,memory_mode) || body.len()>bound
            || (method=="GET" && !body.is_empty()) || headers.len()>6
            || headers.iter().any(|(k,v)| {
                (!matches!(k.as_str(),"x-dreaming-view"|"origin"|"host"|"content-type"|"sec-fetch-site")
                    && !(method=="GET" && path=="/api/v1/chat" && k=="x-dreaming-chat-prefix"))
                || v.len()>256 || (k=="x-dreaming-chat-prefix" && !prefix(v)) || !names.insert(k.clone())
            }) {return Err("unsupported fixture frame".into());}
        if method=="GET" && path=="/api/v1/chat" && !names.contains("x-dreaming-chat-prefix") {
            return Err("missing actual renderer chat prefix".into());
        }
        if path==project_notes::ROUTE && !matches!(serde_json::from_str::<project_notes::Query>(&body)?,project_notes::Query::List{..}) {
            return Err("Notes fixture permits List only".into());
        }
        if is_memory {
            if body.as_bytes().iter().find(|b|!b.is_ascii_whitespace())!=Some(&b'{') {
                return Err("memory fixture requires an object".into());
            }
            let q:agent_memory::Query=serde_json::from_str(&body)?;
            if !q.valid() || matches!(&q,agent_memory::Query::Save{body,..} if !synthetic_statement(body)) {
                return Err("unsupported memory fixture query".into());
            }
        }
        let mut req=Request::builder().method(method.as_str()).uri(format!("dreaming://localhost{path}"));
        for (key,value) in headers {req=req.header(key,value);}
        let reply=app.handle(if deny {"different-qualification-window"} else {WINDOW},req.body(body.into_bytes())?).await;
        if reply.headers().contains_key(header::SET_COOKIE) || reply.status().is_redirection()
            || reply.headers().get(header::CACHE_CONTROL).and_then(|h|h.to_str().ok())!=Some("no-store")
            || (is_memory && reply.body().len()>agent_memory::MAX_RESPONSE_BYTES) {
            return Err("unexpected private response".into());
        }
        Ok(json!({"status":reply.status().as_u16(),"content_type":reply.headers().get(header::CONTENT_TYPE).and_then(|h|h.to_str().ok()),
            "cache_control":"no-store","body":std::str::from_utf8(reply.body())?}))
    }
    #[tokio::main(flavor="current_thread")]
    pub async fn run()->Result<()> {
        let mut args=std::env::args_os().skip(1);
        let memory_mode=match args.next(){
            None=>false,
            Some(arg) if arg.as_os_str()==std::ffi::OsStr::new("--agent-memory") && args.next().is_none()=>true,
            _=>return Err("fixture accepts only its named owner-memory mode or no arguments".into()),
        };
        if std::env::vars_os().any(|(k,_)|k.to_string_lossy().starts_with("DREAMING_")) {
            return Err("fixture accepts no provider configuration".into());
        }
        let temp=tempfile::tempdir()?; let root=temp.path().canonicalize()?;
        let mut projects=[Project::init(&root,Selection::Home)?,Project::init(&root,Selection::A)?,Project::init(&root,Selection::B)?];
        if projects[0].physical==projects[1].physical || projects[0].physical==projects[2].physical || projects[1].physical==projects[2].physical {
            return Err("fixture roots not distinct".into());
        }
        let mut selected=Selection::Home; let mut app=projects[0].open(selected,memory_mode)?;
        let mut deny_next=false; let mut deny_memory_next=false; let mut advanced=false;
        let mut input=io::stdin().lock(); let mut output=io::stdout().lock();
        loop {
            let mut raw=Vec::new();let n=input.by_ref().take(MAX_FRAME+1).read_until(b'\n',&mut raw)?;
            if n==0 {break;}
            if n as u64>MAX_FRAME || raw.last()!=Some(&b'\n') {return Err("fixture input length".into());}
            let msg:Input=serde_json::from_slice(&raw).map_err(|_|"invalid fixture input")?;
            let idx=selected.index();
            let result=match msg {
                Input::DenyNext if !deny_next && !deny_memory_next && selected!=Selection::Home => {deny_next=true;json!({"armed":true})}
                Input::DenyMemoryNext if memory_mode && !deny_next && !deny_memory_next && selected!=Selection::Home => {
                    deny_memory_next=true;json!({"armed":true})
                }
                Input::Select{project} if project!=selected && !deny_next && !deny_memory_next => {
                    projects[idx].guard_unrelated(&app,selected).await?; drop(app); projects[idx].check()?;
                    selected=project;app=projects[selected.index()].open(selected,memory_mode)?;
                    json!({"selected":selected.name(),"unrelated_state_verified":true})
                }
                Input::Restart if !deny_next && !deny_memory_next => {
                    projects[idx].guard_unrelated(&app,selected).await?;drop(app);projects[idx].check()?;
                    app=projects[idx].open(selected,memory_mode)?;
                    json!({"restarted":selected.name(),"same_physical_object":true,"unrelated_state_verified":true})
                }
                Input::AdvanceFixedTurn if selected==Selection::A && !advanced && !deny_next && !deny_memory_next => {
                    projects[idx].guard_unrelated(&app,selected).await?;drop(app);projects[idx].later()?;
                    app=projects[idx].open(selected,memory_mode)?;advanced=true;
                    json!({"advanced":"synthetic-settled-turn","same_physical_object":true,"unrelated_state_verified":true})
                }
                Input::Request{method,path,headers,body} => {
                    let is_enrollment=path==agent_enrollment::ROUTE && method=="POST";
                    let is_memory=path==agent_memory::ROUTE && method=="POST";
                    let deny=(is_enrollment && std::mem::take(&mut deny_next))
                        || (memory_mode && is_memory && std::mem::take(&mut deny_memory_next));
                    // Archive is allowed only when the exact independently
                    // expected later first row is changed by the actual UI.
                    if path==ARCHIVE {
                        if selected!=Selection::A || !advanced {return Err("unsupported archive stage".into());}
                        let row=&projects[idx].expected["threads"][0];
                        let old=row["archiveRevision"].as_u64().ok_or("archive epoch")?;
                        let before=row["archived"].as_bool().ok_or("archive status")?;
                        let q:Value=serde_json::from_str(&body)?;
                        if !matches!(old,4|5) || q!=json!({"projectId":projects[idx].id,"threadId":row["id"],"turnId":row["turnId"],
                            "titleRevision":0,"pinRevision":0,"archiveRevision":old,"archived":!before}) {
                            return Err("unsupported archive request".into());
                        }
                    }
                    let reply=dispatch(&app,method,path.clone(),headers,body.clone(),deny,memory_mode).await?;
                    if path==ARCHIVE {
                        if reply["status"]!=200 {return Err("archive not confirmed".into());}
                        let value:Value=serde_json::from_str(reply["body"].as_str().ok_or("archive body")?)?;
                        projects[idx].archive_expected(&body,&value)?;
                    }
                    reply
                }
                _=>return Err("unsupported fixture control".into())
            };
            let bytes=serde_json::to_vec(&result)?;
            if bytes.len()+1>MAX_OUTPUT {return Err("fixture output length".into());}
            output.write_all(&bytes)?;output.write_all(b"\n")?;output.flush()?;
        }
        if deny_next || deny_memory_next {return Err("unconsumed denial".into());}
        projects[selected.index()].guard_unrelated(&app,selected).await?;drop(app);
        for project in projects {project.check()?;}
        Ok(())
    }
}
#[cfg(feature="desktop")]
fn main()->Result<(),Box<dyn std::error::Error>> {fixture::run()}
#[cfg(not(feature="desktop"))]
fn main()->std::process::ExitCode {eprintln!("Build this fixture with --features desktop.");std::process::ExitCode::from(2)}
