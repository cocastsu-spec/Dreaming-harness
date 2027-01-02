//! Per-chat, advisory-only Supervisor. Persist the registry in the same transaction
//! as the runtime's outbox. An accepted command is never a delivery receipt.
//!
//! A chat is looked up using the authenticated owner and project. The runtime
//! resolves current profile, actor bindings and grants, not the browser. The
//! operator wire type intentionally has no "observe event", "reply" or "accept".
//! No global session access or private provider payloads enter the timeline.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

mod activity;
mod dispatch;
mod runtime;

pub use activity::{Activity, Observation};
pub use dispatch::{Author, Delivery, Effect, Message, Reply};
pub use runtime::{Page, PageCursor, Scope, WorkspacePanel};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatKey {
    pub owner_id: String,
    pub project_id: String,
    pub thread_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilePin {
    pub profile_id: String,
    pub profile_version: u64,
    /// Immutable digest of the complete resolved model/prompt/skills/policy manifest.
    pub manifest_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub thread_id: String,
    pub agent_id: String,
    pub mission_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub target: Target,
    pub observe: bool,
    pub send: bool,
}

/// This service argument is never deserialized from a client request.
pub struct Context {
    pub owner_id: String,
    pub project_id: String,
    pub request_id: String,
    pub generation: u64,
    pub at_ms: u64,
    pub approved_profile: Option<ProfilePin>,
    pub grant_ceiling: Vec<Grant>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "action",
    content = "payload",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    #[serde(rename = "supervisor.attach")]
    Attach {
        thread_id: String,
        profile_id: String,
    },
    #[serde(rename = "supervisor.enable")]
    Enable { thread_id: String },
    #[serde(rename = "supervisor.disable")]
    Disable { thread_id: String },
    #[serde(rename = "supervisor.configure")]
    Configure {
        thread_id: String,
        grants: Vec<Grant>,
        stall_ms: Option<u64>,
    },
    #[serde(rename = "supervisor.ask")]
    Ask { thread_id: String, text: String },
    #[serde(rename = "supervisor.send")]
    Send {
        thread_id: String,
        recipient: Target,
        text: String,
    },
}

impl Command {
    pub fn thread_id(&self) -> &str {
        match self {
            Self::Attach { thread_id, .. }
            | Self::Enable { thread_id }
            | Self::Disable { thread_id }
            | Self::Configure { thread_id, .. }
            | Self::Ask { thread_id, .. }
            | Self::Send { thread_id, .. } => thread_id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Error {
    Invalid,
    NotAttached,
    ProfileMismatch,
    Denied,
    Disabled,
    Draining,
    StaleGeneration,
    StaleCursor,
    Conflict,
    UnknownMessage,
    InvalidTransition,
    GenerationExhausted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Supervisor: {self:?}")
    }
}
impl std::error::Error for Error {}

/// Read projection, not the persisted registry. Never substitute it for authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Panel {
    pub thread_id: String,
    pub conversation_id: String,
    pub enabled: bool,
    pub generation: u64,
    pub profile: ProfilePin,
    pub pending_cancellation: usize,
    pub grants: Vec<Grant>,
    pub stall_ms: Option<u64>,
    pub observations: Vec<Observation>,
    pub history: Vec<Message>,
}

/// Borrowed attachment metadata for the host's existing authorization checks.
/// Not a wire projection or authority; contains no observations or history.
pub struct AttachmentMetadata<'a> {
    pub profile: &'a ProfilePin,
    pub grants: &'a [Grant],
    pub generation: u64,
    pub enabled: bool,
}

#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Registry {
    // One slot per owner/project/thread. Vec allows a lossless structured JSON key.
    chats: Vec<Chat>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Chat {
    key: ChatKey,
    conversation_id: String,
    profile: ProfilePin,
    enabled: bool,
    generation: u64,
    grants: Vec<Grant>,
    stall_ms: Option<u64>,
    watches: Vec<activity::Watch>,
    recent: VecDeque<Observation>,
    history: Vec<Message>,
    // Durable command IDs for exact idempotency, including old enable/disable retries.
    requests: BTreeMap<String, (u64, Command)>,
}

fn valid_digest(digest: &str) -> bool {
    let raw = digest.strip_prefix("sha256:").unwrap_or(digest);
    raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 1024 && !id.chars().any(char::is_control)
}

fn permitted(ceiling: &[Grant], g: &Grant) -> bool {
    ceiling
        .iter()
        .any(|c| c.target == g.target && (!g.observe || c.observe) && (!g.send || c.send))
}

fn check_grants(grants: &[Grant], ceiling: &[Grant]) -> Result<(), Error> {
    for (i, g) in grants.iter().enumerate() {
        if !valid(&g.target.thread_id)
            || !valid(&g.target.agent_id)
            || g.target.mission_id.as_deref().is_some_and(|m| !valid(m))
            || !(g.observe || g.send)
            || grants[..i].iter().any(|p| p.target == g.target)
        {
            return Err(Error::Invalid);
        }
        if !permitted(ceiling, g) {
            return Err(Error::Denied);
        }
    }
    Ok(())
}

impl Chat {
    fn panel(&self) -> Panel {
        let mut panel = self.header();
        panel.history = self.history.clone();
        panel.observations = self.recent.iter().cloned().collect();
        panel
    }

    fn header(&self) -> Panel {
        Panel {
            thread_id: self.key.thread_id.clone(),
            conversation_id: self.conversation_id.clone(),
            generation: self.generation,
            enabled: self.enabled,
            profile: self.profile.clone(),
            grants: self.grants.clone(),
            stall_ms: self.stall_ms,
            observations: Vec::new(),
            pending_cancellation: self
                .history
                .iter()
                .filter(|m| m.state == Delivery::Cancelling)
                .count(),
            history: Vec::new(),
        }
    }

    fn active(&self, generation: u64) -> Result<(), Error> {
        if self.generation != generation {
            return Err(Error::StaleGeneration);
        }
        if !self.enabled {
            return Err(Error::Disabled);
        }
        Ok(())
    }

    fn observe_allowed(&self, target: &Target) -> bool {
        self.grants.iter().any(|g| g.observe && &g.target == target)
    }

    fn can_send(&self, target: &Target) -> bool {
        self.grants.iter().any(|g| g.send && &g.target == target)
    }

    fn fence(&mut self) -> Result<(), Error> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(Error::GenerationExhausted)?;
        // Outbound peer delivery may have raced shutdown; never stop a peer's turn.
        self.fence_pending();
        for watch in &mut self.watches {
            watch.disarm();
        }
        Ok(())
    }
}

impl Registry {
    fn chat_mut(&mut self, key: &ChatKey) -> Result<&mut Chat, Error> {
        self.chats
            .iter_mut()
            .find(|c| &c.key == key)
            .ok_or(Error::NotAttached)
    }

    /// Operator-only read after the caller has independently authorized this chat.
    pub fn panel(&self, key: &ChatKey) -> Option<Panel> {
        self.chats.iter().find(|c| &c.key == key).map(Chat::panel)
    }

    /// Host-only metadata lookup using the same exact key as panel().
    pub fn attachment_metadata(&self, key: &ChatKey) -> Option<AttachmentMetadata<'_>> {
        self.chats
            .iter()
            .find(|c| &c.key == key)
            .map(|c| AttachmentMetadata {
                profile: &c.profile,
                grants: &c.grants,
                generation: c.generation,
                enabled: c.enabled,
            })
    }

    pub fn dispatch(&mut self, ctx: &Context, command: Command) -> Result<Panel, Error> {
        let key = ChatKey {
            owner_id: ctx.owner_id.clone(),
            project_id: ctx.project_id.clone(),
            thread_id: command.thread_id().to_owned(),
        };
        self.apply(ctx, key.clone(), command)?;
        self.panel(&key).ok_or(Error::NotAttached)
    }

    fn apply(&mut self, ctx: &Context, key: ChatKey, command: Command) -> Result<(), Error> {
        if key.thread_id != command.thread_id() {
            return Err(Error::Denied);
        }
        if !valid(&key.owner_id)
            || !valid(&key.project_id)
            || !valid(&key.thread_id)
            || !valid(&ctx.request_id)
        {
            return Err(Error::Invalid);
        }
        let chat = match self.chats.iter_mut().find(|c| c.key == key) {
            Some(chat) => chat,
            None => {
                let Command::Attach { profile_id, .. } = &command else {
                    return Err(Error::NotAttached);
                };
                let profile = ctx
                    .approved_profile
                    .as_ref()
                    .ok_or(Error::ProfileMismatch)?;
                if ctx.generation != 0 {
                    return Err(Error::StaleGeneration);
                }
                if !valid(profile_id)
                    || &profile.profile_id != profile_id
                    || profile.profile_version == 0
                    || !valid_digest(&profile.manifest_digest)
                {
                    return Err(Error::ProfileMismatch);
                }
                // Origin chat only. In particular, Mission membership is never an implicit grant.
                let grants: Vec<_> = ctx
                    .grant_ceiling
                    .iter()
                    .filter(|g| {
                        g.observe
                            && g.target.thread_id == key.thread_id
                            && g.target.mission_id.is_none()
                    })
                    .map(|g| Grant {
                        target: g.target.clone(),
                        observe: true,
                        send: false,
                    })
                    .collect();
                check_grants(&grants, &ctx.grant_ceiling)?;
                let chat = Chat {
                    key,
                    conversation_id: format!("supervisor:{}", ctx.request_id),
                    profile: profile.clone(),
                    enabled: true,
                    generation: 1,
                    grants,
                    stall_ms: None,
                    watches: vec![],
                    recent: VecDeque::new(),
                    history: vec![],
                    requests: BTreeMap::from([(ctx.request_id.clone(), (0, command))]),
                };
                if self
                    .chats
                    .iter()
                    .any(|c| c.conversation_id == chat.conversation_id)
                {
                    return Err(Error::Conflict);
                }
                self.chats.push(chat);
                return Ok(());
            }
        };
        if let Some((generation, original)) = chat.requests.get(&ctx.request_id) {
            if generation != &ctx.generation || original != &command {
                return Err(Error::Conflict);
            }
            check_grants(&chat.grants, &ctx.grant_ceiling)?;
            return Ok(());
        }
        if ctx.generation != chat.generation {
            return Err(Error::StaleGeneration);
        }
        if !matches!(command, Command::Disable { .. } | Command::Configure { .. }) {
            check_grants(&chat.grants, &ctx.grant_ceiling)?;
        }
        match &command {
            Command::Attach { profile_id, .. } => {
                if profile_id != &chat.profile.profile_id
                    || ctx.approved_profile.as_ref() != Some(&chat.profile)
                {
                    return Err(Error::ProfileMismatch);
                }
            }
            Command::Enable { .. } if !chat.enabled => {
                if chat.history.iter().any(|m| m.state == Delivery::Cancelling) {
                    return Err(Error::Draining);
                }
                if ctx.approved_profile.as_ref() != Some(&chat.profile) {
                    return Err(Error::ProfileMismatch);
                }
                chat.fence()?;
                chat.enabled = true;
            }
            Command::Disable { .. } if chat.enabled => {
                chat.fence()?;
                chat.enabled = false;
                let retained = chat
                    .grants
                    .iter()
                    .filter(|g| permitted(&ctx.grant_ceiling, g))
                    .cloned()
                    .collect();
                chat.replace_grants(retained);
            }
            Command::Enable { .. } | Command::Disable { .. } => {
                check_grants(&chat.grants, &ctx.grant_ceiling)?
            }
            Command::Configure {
                grants, stall_ms, ..
            } => {
                if *stall_ms == Some(0) {
                    return Err(Error::Invalid);
                }
                check_grants(grants, &ctx.grant_ceiling)?;
                if &chat.grants != grants || chat.stall_ms != *stall_ms {
                    chat.fence()?;
                    chat.replace_grants(grants.clone());
                    chat.stall_ms = *stall_ms;
                }
            }
            Command::Ask { text, .. } => chat.queue(ctx, None, text)?,
            Command::Send {
                recipient, text, ..
            } => chat.queue(ctx, Some(recipient), text)?,
        }
        chat.requests
            .insert(ctx.request_id.clone(), (ctx.generation, command));
        Ok(())
    }
}
