//! A choice belongs to one desktop and one service. Never retain the service
//! or its database lease while waiting on a native folder picker.
use super::*;
use same_file::Handle;
use std::sync::Weak;
pub mod recent;

pub struct Origin {
    root: PathBuf,
    selected: Option<PathBuf>,
    // Retain the selection allocation's weak identity even without a host.
    // Never keep a directory handle, service or Store lease alive for a dialog.
    approved: Option<Weak<Handle>>,
    instance: Option<Weak<Embedded>>,
}

pub struct Destination {
    path: PathBuf,
    directory: Option<Handle>,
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
            selected: current.as_ref().map(|p| p.path.clone()),
            approved: current.as_ref().map(|p| Arc::downgrade(&p.approved)),
            instance: host.map(Arc::downgrade),
        })
    }

    // Called under the exclusive Controller lock. Changes via UI requests,
    // provider replacement, reconnect or a nested menu cannot race this step.
    pub fn navigate(&self, origin: &Origin, next: &Destination) -> bool {
        if !self.origin().is_some_and(|active| origin.same(&active)) {
            return false;
        }
        match &next.directory {
            Some(expected)
                if canonical(&next.path).is_ok_and(|p| p == next.path)
                    && Handle::from_path(&next.path).is_ok_and(|h| h == *expected) => {}
            None if next.home && missing(&next.path) => {}
            _ => return false,
        }
        if next.home {
            self.home().is_ok()
        } else {
            self.choose(&next.path).is_ok()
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
        if Some(&path) == self.selected.as_ref() {
            if let Some(instance) = &self.instance {
                let approved = self
                    .approved
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .ok_or_else(invalid)?;
                verify_project(&path, &approved)?;
                if !instance
                    .upgrade()
                    .is_some_and(|host| host.matches_project(&approved))
                {
                    return Err(invalid());
                }
                return Ok(None);
            }
        }
        let directory = if home && missing(&path) {
            None
        } else {
            if canonical(&path)? != path {
                return Err(invalid());
            }
            Some(Handle::from_path(&path)?)
        };
        Ok(Some(Destination {
            path,
            directory,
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
        format!("Switch to {name}?\n\n{warning}\n\nThe current project's edit and local status permissions will end.")
    }
}
