//! One ephemeral comparison anchor, not a grant or a repository identifier
//! for display. Keep handles open only while retaining the prior observation.
//! A change of owner, scope or grant still requires the caller to discard it.
use super::repository::{dir, file, plain, resolve};
use same_file::Handle;
use std::path::Path;

#[derive(PartialEq, Eq)]
pub(crate) struct Identity {
    anchors: [Handle; 6],
    config_digest: String,
    head_digest: String,
    tip: Option<Vec<u8>>,
}

fn directory(path: &Path) -> Option<Handle> {
    dir(path)?;
    Handle::from_path(path).ok()
}

/// Compare the directory *objects*, not just their spelling. A branch switch
/// can preserve the commit; conversely an advancing branch can preserve HEAD
/// text. Bind both. Index writes and normal file edits must remain comparable.
/// No claim of an atomic filesystem snapshot or detecting a no-op in-place init.
pub(crate) fn identity(project: &Path) -> Option<Identity> {
    let owner = directory(project)?;
    let root = project.join(".git");
    let metadata = directory(&root)?;
    let objects = directory(&root.join("objects"))?;
    let refs = directory(&root.join("refs"))?;
    for marker in ["commondir", "index.lock", "HEAD.lock", "packed-refs.lock"] {
        if plain(&root.join(marker))?.is_some() {
            return None;
        }
    }
    let config = root.join("config");
    let head = root.join("HEAD");
    let config_digest = dreaming_slp::sha256(&file(&config, 128 * 1024)??);
    let head_digest = dreaming_slp::sha256(&file(&head, 2048)??);
    Some(Identity {
        anchors: [
            owner,
            metadata,
            objects,
            refs,
            Handle::from_path(config).ok()?,
            Handle::from_path(head).ok()?,
        ],
        config_digest,
        head_digest,
        tip: resolve(&root)?,
    })
}
