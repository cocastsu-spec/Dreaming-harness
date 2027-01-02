//! Native-only selected conversation proof. No router, Wry IPC, provider,
//! filesystem destination or file write. Never call from a renderer request.
use super::*;
pub use crate::native::chat_export::{
    ExportIdentity, ExportProposal, ExportRole, ExportRow, VerifiedChatExport,
};

impl Embedded {
    /// Called by the trusted native menu adapter only, after its current view
    /// pull. The returned value is data for exact owner review, not authority.
    pub fn prepare_chat_export(&self, proposal: &ExportProposal) -> Result<VerifiedChatExport, Error> {
        // A deliberate preview must not rotate credentials, renew a session,
        // or turn stale rendered state into a valid readback. Keep the existing
        // rotation lease during the short read-only proof and fail closed.
        let _rotation = self.rotation.try_read().map_err(|_| Error::Conflict)?;
        if self.fresh() != Some(true) {
            return Err(Error::Conflict);
        }
        let proof = self.chat.verify_chat_export(&self.native_host, &self.project, proposal)?;
        if self.fresh() != Some(true) {
            return Err(Error::Conflict);
        }
        Ok(proof)
    }

    /// Require a fresh proposal and complete host proof again after explicit
    /// native preview/destination consent. No save, retry or side effect here.
    /// A future native caller still owns its modal/window and destination.
    pub fn revalidate_chat_export(
        &self, prepared: &VerifiedChatExport, proposal: &ExportProposal,
    ) -> Result<VerifiedChatExport, Error> {
        let current = self.prepare_chat_export(proposal)?;
        if !prepared.same_prepared(&current) {
            return Err(Error::Conflict);
        }
        Ok(current)
    }
}

#[cfg(test)]
mod tests;
