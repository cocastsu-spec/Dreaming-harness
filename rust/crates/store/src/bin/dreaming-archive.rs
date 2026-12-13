//! Offline-only migration of an exported SQLite snapshot; never a live database.
use dreaming_store::archive::{migrate, rollback};
use std::{env, path::Path};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice(){
        [action,src,out,sha,project,owner] if action=="migrate"=>{
            let h=migrate(Path::new(src),Path::new(out),sha,project,owner)?;
            println!("Archived {} missions, read-only. No executions resumed.",h.missions.len());
        }
        [action,archive,out,sha] if action=="rollback"=>{
            rollback(Path::new(archive),Path::new(out),sha)?;
            println!("Restored a byte-verified standalone snapshot.");
        }
        _=>return Err("use: dreaming-archive migrate t3.snapshot.sqlite3 NEW_PRIVATE_DIR SHA256 PROJECT OWNER | rollback ARCHIVE restored.snapshot.sqlite3 SHA256".into())
    }
    Ok(())
}
