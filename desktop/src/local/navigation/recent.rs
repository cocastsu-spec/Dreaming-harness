//! The desktop shell alone owns these temporary directory handles. No browser
//! lookup, stored project list or host credentials. A menu ID cannot name a
//! different project after history changes.
use super::*;

const LIMIT: usize = 5;

#[derive(Default)]
pub struct Recent {
    epoch: u64,
    folders: Vec<Arc<Destination>>,
}

pub struct Row {
    pub id: String,
    pub label: String,
    pub enabled: bool,
}

impl Recent {
    fn reset_rows(&mut self) -> bool {
        if let Some(next) = self.epoch.checked_add(1) {
            self.epoch = next;
            true
        } else {
            self.folders.clear();
            false
        }
    }

    // Only after a confirmed successful switch, never on startup, failure,
    // prompt cancellation or reconnect. Home is deliberately absent.
    pub fn visited(&mut self, next: Arc<Destination>) -> Vec<Row> {
        if !self.reset_rows() {
            return Vec::new();
        }
        let home = next.home;
        if !home && next.directory.is_some() {
            self.folders
                .retain(|f| f.path != next.path && f.directory != next.directory);
            self.folders.insert(0, next);
            self.folders.truncate(LIMIT);
        }
        self.folders
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                // Only a basename. Escape native menu accelerators; even
                // duplicate names have distinct numbers and IDs. The full path
                // is always shown in the separate confirmation before a switch.
                let name = f.path.file_name()?.to_str()?.replace('&', "&&");
                Some(Row {
                    id: self.id(i),
                    label: format!("{}. {name}", i + 1),
                    enabled: i != 0 || home,
                })
            })
            .collect()
    }

    fn id(&self, index: usize) -> String {
        format!("recent-{}-{index}", self.epoch)
    }

    pub fn clear_id(&self) -> String {
        format!("recent-clear-{}", self.epoch)
    }

    pub fn clear(&mut self) {
        self.reset_rows();
        self.folders.clear();
    }

    // Reuse the picker checks before displaying the prompt, matching the
    // stored handle too. Desktop::navigate repeats the identity checks after.
    pub fn resolve(&self, origin: &Origin, id: &str) -> io::Result<Option<Destination>> {
        let saved = self
            .folders
            .iter()
            .enumerate()
            .find(|(n, _)| self.id(*n) == id)
            .map(|(_, f)| f)
            .ok_or_else(invalid)?;
        if !saved.owner.ptr_eq(&origin.owner) {
            return Err(invalid());
        }
        let Some(candidate) = origin.choose(Some(saved.path.clone()))? else {
            return Ok(None);
        };
        if candidate.migrate || candidate.path != saved.path
            || candidate.directory != saved.directory || candidate.binding != saved.binding {

            return Err(invalid());
        }
        Ok(Some(candidate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, Desktop, Recent) {
        let tmp = tempfile::tempdir().unwrap();
        let desk = Desktop::new(&tmp.path().join("private")).unwrap();
        (tmp, desk, Recent::default())
    }
    fn go(desk: &Desktop, recent: &mut Recent, path: Option<&Path>) -> Vec<Row> {
        let from = desk.origin().unwrap();
        let dest = Arc::new(from.choose(path.map(Path::to_path_buf)).unwrap().unwrap());
        assert!(desk.navigate(&from, &dest));
        recent.visited(dest)
    }

    #[test]
    fn current_row_is_disabled_clear_does_not_change_last_project() {
        let (tmp, desk, mut recent) = open();
        let a = tmp.path().join("owner-a").join("Đồ & án");
        let b = tmp.path().join("owner-b").join("Đồ & án");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let first = go(&desk, &mut recent, Some(&a));
        let two = go(&desk, &mut recent, Some(&b));
        assert_eq!(two.len(), 2);
        assert!(!two[0].enabled && two[1].enabled);
        assert_eq!(&two[0].label, "1. Đồ && án");
        assert_eq!(&two[1].label, "2. Đồ && án");
        assert!(!two.iter().any(|r| r.id.contains("owner")));
        let now = desk.origin().unwrap();
        assert!(recent.resolve(&now, &first[0].id).is_err());
        assert!(recent.resolve(&now, &two[0].id).unwrap().is_none());
        let previous = recent.resolve(&now, &two[1].id).unwrap().unwrap();
        assert_eq!(previous.path, a.canonicalize().unwrap());
        assert!(previous
            .prompt(provider::Preflight::Draft)
            .contains("Unsent"));
        let original = fs::read(desk.root.join("last-project")).unwrap();
        let clear = recent.clear_id();
        recent.clear();
        assert_ne!(clear, recent.clear_id());
        assert!(recent.resolve(&now, &two[1].id).is_err());
        assert_eq!(fs::read(desk.root.join("last-project")).unwrap(), original);
        assert!(now.same(&desk.origin().unwrap()));
        drop(desk);
        let reopened = Desktop::new(&tmp.path().join("private")).unwrap();
        assert!(Recent::default()
            .resolve(&reopened.origin().unwrap(), &two[1].id)
            .is_err());
    }

    #[test]
    fn home_excluded_dedup_bound_and_no_old_grant_or_stale_destination() {
        let (tmp, desk, mut recent) = open();
        for i in 0..6 {
            let p = tmp.path().join(format!("project{i}"));
            fs::create_dir(&p).unwrap();
            let rows = go(&desk, &mut recent, Some(&p));
            assert_eq!(rows.len(), (i + 1).min(LIMIT));
        }
        let target = desk.edit_target().unwrap();
        assert!(desk.allow_edits(&target, true));
        assert!(desk.allow_status(desk.status_target().unwrap(), true));
        let rows = go(&desk, &mut recent, None);
        assert!(rows
            .iter()
            .all(|r| r.enabled && !r.label.contains("project0")));
        let home = desk.origin().unwrap();
        let back = Arc::new(recent.resolve(&home, &rows[0].id).unwrap().unwrap());
        assert!(desk.navigate(&home, &back));
        let rows = recent.visited(back);
        assert_eq!(rows.len(), LIMIT);
        assert!(rows[1].label.ends_with("project4"));
        assert!(!desk.allow_edits(&target, true));
        let now = desk.origin().unwrap();
        let old = recent.resolve(&now, &rows[1].id).unwrap().unwrap();
        let root = tmp.path().join("project4");
        fs::rename(&root, tmp.path().join("moved")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(recent.resolve(&now, &rows[1].id).is_err());
        assert!(!desk.navigate(&now, &old));
        assert!(now.same(&desk.origin().unwrap()));
    }

    #[test]
    fn recent_destination_is_not_a_cold_legacy_confirmation_or_new_desktop_owner() {
        let (tmp, desk, mut recent)=open();
        let folder=tmp.path().join("old project");
        fs::create_dir(&folder).unwrap();
        let rows=go(&desk,&mut recent,Some(&folder));
        let old=desk.origin().unwrap();
        let pointer=desk.root.join("last-project");
        let root=desk.root.clone();
        let legacy=folder.canonicalize().unwrap().to_str().unwrap().as_bytes().to_vec();
        drop(desk);
        fs::write(&pointer,&legacy).unwrap();
        let reopened=Desktop::new(&root).unwrap();
        assert!(reopened.current().is_none());
        let now=reopened.origin().unwrap();
        assert!(!old.same(&now));
        assert!(recent.resolve(&now,&rows[0].id).is_err());
        let explicit=now.choose(Some(folder)).unwrap().unwrap();
        assert!(explicit.migrate);
        assert!(explicit.prompt(provider::Preflight::Clear).contains("only the path"));
        assert_eq!(fs::read(pointer).unwrap(),legacy);
    }

    #[cfg(unix)]
    #[test]
    fn alias_to_private_storage_and_overflow_fail_closed() {
        let (tmp, desk, mut recent) = open();
        let first = tmp.path().join("first");
        fs::create_dir(&first).unwrap();
        go(&desk, &mut recent, Some(&first));
        let rows = go(&desk, &mut recent, None);
        fs::rename(&first, tmp.path().join("saved")).unwrap();
        std::os::unix::fs::symlink(&desk.root, &first).unwrap();
        let now = desk.origin().unwrap();
        assert!(recent.resolve(&now, &rows[0].id).is_err());
        recent.epoch = u64::MAX;
        assert!(go(&desk, &mut recent, Some(&tmp.path().join("saved"))).is_empty());
        assert!(recent.folders.is_empty());
    }
}
