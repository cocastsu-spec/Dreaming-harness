//! Server-only HTTPS transport. Construct with a trusted deployment origin, never a
//! browser URL. Run on the host's blocking worker, not a renderer or async executor.
use crate::{CredentialSlot, Error, Resource, Transport, MAX_BODY_BYTES};
use std::time::Duration;
use ureq::http::{header, HeaderValue, Uri};
use ureq::Agent;

/// The host's secret store must authorize the exact (credential, origin) pair.
/// On revocation return None; replace the entire Router on grant/identity rotation.
/// Secrets are borrowed for a request and are never part of a router snapshot.
pub trait CredentialStore {
    fn bearer_for(&self, credential: CredentialSlot, approved_origin: &str) -> Option<&str>;
}

pub struct Https<S> {
    agent: Agent,
    origin: String,
    slot: CredentialSlot,
    store: S,
}

fn client_config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(5)))
        .timeout_connect(Some(Duration::from_secs(2)))
        .max_response_header_size(32 * 1024)
}

impl<S: CredentialStore> Https<S> {
    /// The stock Cockpit Native Rust service also supports literal loopback HTTP.
    /// Never resolve names or permit plaintext on another interface.
    pub fn approved(approved_origin: &str, slot: CredentialSlot, store: S) -> Result<Self, Error> {
        if let Some(port) = approved_origin.strip_prefix("http://127.0.0.1:") {
            let port = port
                .parse::<u16>()
                .map_err(|_| Error::InvalidConfiguration)?;
            if port == 0 || approved_origin != format!("http://127.0.0.1:{port}") {
                return Err(Error::InvalidConfiguration);
            }
            return Ok(Self {
                agent: client_config().https_only(false).build().into(),
                origin: approved_origin.into(),
                slot,
                store,
            });
        }
        Self::new(approved_origin, slot, store)
    }

    /// Bare HTTPS origin including an optional non-zero port. No userinfo, path,
    /// query, fragment, proxy, redirect, or user-selected trust roots.
    pub fn new(approved_origin: &str, slot: CredentialSlot, store: S) -> Result<Self, Error> {
        let uri: Uri = approved_origin
            .parse()
            .map_err(|_| Error::InvalidConfiguration)?;
        let authority = uri.authority().ok_or(Error::InvalidConfiguration)?;
        let host = authority.host();
        let expected = match authority.port_u16() {
            Some(0) => return Err(Error::InvalidConfiguration),
            Some(port) => format!("https://{host}:{port}"),
            None => format!("https://{host}"),
        };
        if approved_origin != expected || host.is_empty() || host.contains('%') {
            return Err(Error::InvalidConfiguration);
        }
        Ok(Self {
            agent: client_config().build().into(),
            origin: expected,
            slot,
            store,
        })
    }
}

impl<S: CredentialStore> Transport for Https<S> {
    fn get(&mut self, slot: CredentialSlot, resource: Resource) -> Result<(u16, Vec<u8>), Error> {
        if slot != self.slot {
            return Err(Error::Forbidden);
        }
        let token = self
            .store
            .bearer_for(slot, &self.origin)
            .ok_or(Error::Unauthorized)?;
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Unauthorized);
        }
        let mut auth =
            HeaderValue::try_from(format!("Bearer {token}")).map_err(|_| Error::Unauthorized)?;
        auth.set_sensitive(true);
        let mut result = self
            .agent
            .get(format!("{}{}", self.origin, resource.path()))
            .header(header::AUTHORIZATION, auth)
            .header(header::ACCEPT, "application/json")
            .call()
            .map_err(|_| Error::Offline)?;
        let status = result.status().as_u16();
        if status != 200 {
            // Error bodies, redirects, and header values never enter the projection.
            return Ok((status, Vec::new()));
        }
        let bytes = result
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES as u64)
            .read_to_vec()
            .map_err(|err| match err {
                ureq::Error::BodyExceedsLimit(_) => Error::Incompatible,
                _ => Error::Offline,
            })?;
        Ok((status, bytes))
    }
}

#[cfg(test)]
mod tests;
