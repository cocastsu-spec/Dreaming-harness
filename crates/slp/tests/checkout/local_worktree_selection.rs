//! Real local Git; read only metadata and the fixture's benign cwd marker.
//! No PTY, shell, remote route, provider or desktop grant is created.
use super::*;
use std::os::fd::AsRawFd;

fn ids(repo: &Repo) -> (String, String) {
    let live = Inventory::inspect(&repo.git, &repo.main).unwrap();
    let view = serde_json::to_value(live).unwrap();
    (
        view["primary"]["id"].as_str().unwrap().to_owned(),
        view["linked"][0]["id"].as_str().unwrap().to_owned(),
    )
}

fn marker(s: &LocalWorktreeSelection, repo: &Repo) -> String {
    let dir = s.current_directory(&repo.git, &repo.main).unwrap();
    fs::read_to_string(format!("/proc/self/fd/{}/selected-marker", dir.as_raw_fd())).unwrap()
}

#[test]
fn switch_and_restore_distinct_real_dirty_checkout_directories() {
    let repo = Repo::new();
    let child = repo.tree("child");
    fs::write(repo.main.join("selected-marker"), "main").unwrap();
    fs::write(child.join("selected-marker"), "child").unwrap();
    let (a, b) = ids(&repo);
    let primary = LocalWorktreeSelection::capture(&repo.git, &repo.main, &a).unwrap();
    let other = LocalWorktreeSelection::capture(&repo.git, &repo.main, &b).unwrap();
    assert_eq!(marker(&primary, &repo), "main");
    assert_eq!(marker(&other, &repo), "child");
    assert_eq!(marker(&primary, &repo), "main");
    let unrelated = Repo::new();
    assert!(other
        .current_directory(&unrelated.git, &unrelated.main)
        .is_err());
    assert!(
        LocalWorktreeSelection::capture(&repo.git, &repo.main, child.to_str().unwrap()).is_err()
    );
    assert!(LocalWorktreeSelection::capture(&repo.git, &unrelated.main, &b).is_err());
}

#[test]
fn locked_and_replaced_registered_checkouts_do_not_retarget_a_selection() {
    let repo = Repo::new();
    let child = repo.tree("child");
    let (_, id) = ids(&repo);
    let selected = LocalWorktreeSelection::capture(&repo.git, &repo.main, &id).unwrap();
    let arg = git_worktree_arg(&child).unwrap();
    repo.run(&repo.main, &["worktree", "lock", &arg]);
    assert!(selected.current_directory(&repo.git, &repo.main).is_err());
    assert!(LocalWorktreeSelection::capture(&repo.git, &repo.main, &id).is_err());
    repo.run(&repo.main, &["worktree", "unlock", &arg]);
    assert!(selected.current_directory(&repo.git, &repo.main).is_ok());
    let prior = repo.root.join("prior");
    fs::rename(&child, &prior).unwrap();
    fs::create_dir(&child).unwrap();
    fs::copy(prior.join(".git"), child.join(".git")).unwrap();
    // Git still registers the old pathname with the same opaque ID. A stale
    // binding must not authorize even a cwd lookup to the replacement inode.
    assert_eq!(ids(&repo).1, id);
    assert!(selected.current_directory(&repo.git, &repo.main).is_err());
}
