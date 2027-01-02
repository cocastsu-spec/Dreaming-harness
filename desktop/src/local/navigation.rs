//! A choice belongs to one desktop and one service. Never retain the service
//! or its database lease while waiting on a native folder picker.
use super::*;
use same_file::Handle;
use std::sync::Weak;
pub mod recent;

pub struct Origin {
    root: PathBuf,
    owner: Weak<()>,
    saved: SavedSelection,
    selected: Option<PathBuf>,
    // Retain the selection allocation's weak identity even without a host.
    // Never keep a directory handle, service or Store lease alive for a dialog.
    approved: Option<Weak<Handle>>,
    instance: Option<Weak<Embedded>>,
}

pub struct Destination {
    path: PathBuf,
    directory: Option<Arc<Handle>>,
    binding: Option<String>,
    owner: Weak<()>,
    saved: SavedSelection,
    migrate: bool,
    home: bool,
}

impl Desktop {
    pub fn origin(&self) -> Option<Origin> {
        let current = self.active.try_read().ok()?;
        let host = current.as_ref().and_then(|p| p.host.as_ref());
        if host.is_some_and(|h| !h.chat_idle()) {
            return None;
        }
        Some(Origin {
            root: self.root.clone(),
            owner: Arc::downgrade(&self.selection_owner),
            saved: self.saved().ok()?,
            selected: current.as_ref().map(|p| p.path.clone()),
            approved: current.as_ref().map(|p| Arc::downgrade(&p.approved)),
            instance: host.map(Arc::downgrade),
        })
    }

    // Called under the exclusive Controller lock. Changes via UI requests,
    // provider replacement, reconnect or a nested menu cannot race this step.
    pub fn navigate(&self, origin: &Origin, next: &Destination) -> bool {
        if !self.origin().is_some_and(|active| origin.same(&active))
            || !next.owner.ptr_eq(&origin.owner)
            || next.saved != origin.saved
        {
            return false;
        }
        match (&next.directory, &next.binding) {
            (Some(expected), Some(binding)) => self.open_bound(
                &next.path, true, Some(Arc::clone(expected)), Some(binding), &next.saved, next.migrate,
            ).is_ok(),
            (None, None) if next.home && !next.migrate && missing(&next.path)
                && next.path == self.root.join("Workspace") => self.create_home(&next.saved).is_ok(),
            _ => false,
        }
    }
}
fn missing(path: &Path) -> bool {
    matches!(path.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound)
}

impl Origin {
    pub fn unavailable(&self) -> bool {
        self.instance.is_none()
    }
    pub fn same(&self, now: &Origin) -> bool {
        let same_selection = match (&self.approved, &now.approved) {
            (Some(a), Some(b)) => a.ptr_eq(b),
            (None, None) => true,
            _ => false,
        };
        self.root == now.root
            && self.owner.ptr_eq(&now.owner)
            && self.saved == now.saved
            && self.selected == now.selected
            && same_selection
            && match (&self.instance, &now.instance) {
                (Some(a), Some(b)) => a.ptr_eq(b),
                (None, None) => true,
                _ => false,
            }
    }
    /// None means already open: preserve the document, undo state and drafts.
    pub fn choose(&self, folder: Option<PathBuf>) -> io::Result<Option<Destination>> {
        let home = folder.is_none();
        let path = match folder {
            Some(path) => {
                let path = canonical(&path)?;
                if path.starts_with(&self.root) || self.root.starts_with(&path) {
                    return Err(invalid());
                }
                path
            }
            None => self.root.join("Workspace"),
        };
        if !provider::displayable(&path) {
            return Err(invalid());
        }
        let directory = if Some(&path) == self.selected.as_ref() {
            let approved = self.approved.as_ref().and_then(Weak::upgrade).ok_or_else(invalid)?;
            let binding = project_binding(&path,&approved)?;
            self.saved.admit(&path,&binding,false,false)?;
            if let Some(instance) = &self.instance {
                if !instance.upgrade().is_some_and(|host| {
                    host.matches_saved_project(&path,&approved,&binding)
                }) {
                    return Err(invalid());
                }
                return Ok(None);
            }
            Some(approved)
        } else if home && missing(&path) {
            // A saved Home that moved or vanished is not a new Home.
            if self.saved.same_path(&path) {
                return Err(invalid());
            }
            None
        } else {
            if canonical(&path)?.as_os_str() != path.as_os_str() {
                return Err(invalid());
            }
            Some(Arc::new(Handle::from_path(&path)?))
        };
        let binding = directory.as_ref().map(|approved| project_binding(&path,approved)).transpose()?;
        // Only an explicit native confirmation from an unavailable cold
        // selection may migrate that exact legacy spelling. Never treat
        // a retry, recent shortcut, or ordinary chooser as implicit proof.
        let migrate = self.selected.is_none() && self.instance.is_none()
            && self.saved.legacy_for(&path) && binding.is_some();
        if let Some(binding) = &binding {
            self.saved.admit(&path,binding,true,migrate)?;
        }
        Ok(Some(Destination {
            path,
            directory,
            binding,
            owner: self.owner.clone(),
            saved: self.saved.clone(),
            migrate,
            home,
        }))
    }
}

impl Destination {
    pub fn prompt(&self, state: provider::Preflight) -> String {
        let warning = match state {
            provider::Preflight::Draft => "Unsent text will be discarded, including drafts in other chats. Cancel to review or copy them first. Nothing will be sent.",
            provider::Preflight::Clear => "Only saved work can be reopened.",
        };
        let name = if self.home {
            "Dreaming workspace".into()
        } else {
            self.path.display().to_string()
        };
        if self.migrate {
            // Native UI already shows this modal with Cancel as its default.
            // The old record proves only a path, never the original object.
            return format!("Confirm the original project folder:\n{}\n\nDreaming saved only the path in an older version. Its physical directory cannot be verified from that old preference. Confirm only if you know this is the original folder; its saved history will be reopened. Cancel preserves the old selection and database.\n\n{warning}\n\nNo edit or local status permission is restored.",self.path.display());
        }
        format!("Switch to {name}?\n\n{warning}\n\nThe current project's edit and local status permissions will end.")
    }
}
