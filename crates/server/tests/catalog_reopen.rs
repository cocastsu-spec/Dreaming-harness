//! A broken metadata-only child must not strand the user's project on restart.
use dreaming_providers::process::NativeRuntime;
use dreaming_store::Store;
use std::{env, fs, io::Write, path::Path};

fn set_temp(root: &Path) {
    for key in ["TMPDIR", "TEMP", "TMP"] {
        env::set_var(key, root);
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("app-server") {
        // Drop a harmless file, then exit before replying to initialize.
        assert!(env::current_dir()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".catalog-"));
        fs::File::create_new("fixture-residue")
            .unwrap()
            .write_all(b"interrupted")
            .unwrap();
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("project");
    let data = root.join("data");
    let login = root.join("login");
    let probes = root.join("probes");
    for dir in [&project, &login, &probes] {
        fs::create_dir(dir).unwrap();
    }
    let store = Store::open(&data, "test", "owner").unwrap();
    env::set_var("DREAMING_CODEX_BIN", env::current_exe().unwrap());
    env::set_var("CODEX_HOME", &login);
    set_temp(&probes);
    let runtime = NativeRuntime::from_env();
    let catalog = runtime.local_codex_models(&project, &data).await;
    assert_eq!(
        serde_json::to_value(catalog).unwrap()["status"],
        "unavailable"
    );
    drop(store);
    let _reopened = Store::open(&data, "test", "owner").expect("catalog probe stranded store");
    let residue = fs::read_dir(&probes)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        fs::read(residue.join("fixture-residue")).unwrap(),
        b"interrupted"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(residue).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    for dir in [&project, &data, &login] {
        // A redirected system temp directory must not reintroduce this bug.
        set_temp(dir);
        let before = fs::read_dir(dir).unwrap().count();
        let catalog = runtime.local_codex_models(&project, &data).await;
        assert_eq!(
            serde_json::to_value(catalog).unwrap()["status"],
            "unavailable"
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), before);
    }
    println!("PASS catalog_reopen/child-left-residue");
}
