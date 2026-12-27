//! Methods for a runtime-owned transaction. Load one Registry from project storage,
//! check the authoritative chat scope below, then commit it with CAS, receipts and
//! outbox changes. Never hold that transaction over a provider or browser call.
//! Reconcile policy changes as independent transactions before processing new work.

use super::{
    check_grants, valid, Chat, ChatKey, Command, Context, Error, Grant, Panel, Registry, Target,
};
use serde::{Deserialize, Serialize};

/// A server-authorized chat. Neither the route nor request body is authorization.
/// Resolve the ceiling from current access and the pinned profile, not its latest edit.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub context: &'a Context,
    pub thread_id: &'a str,
}

impl Scope<'_> {
    fn key(self) -> Result<ChatKey, Error> {
        let ctx = self.context;
        if !valid(&ctx.owner_id) || !valid(&ctx.project_id) || !valid(self.thread_id) {
            return Err(Error::Invalid);
        }
        check_grants(&ctx.grant_ceiling, &ctx.grant_ceiling)?;
        Ok(ChatKey {
            owner_id: ctx.owner_id.clone(),
            project_id: ctx.project_id.clone(),
            thread_id: self.thread_id.to_owned(),
        })
    }
}

/// Exclusive anchors, not offsets. A concurrent append does not duplicate rows;
/// an evicted observation or changed grant invalidates the page rather than skipping data.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageCursor {
    conversation_id: String,
    generation: u64,
    history_before: Option<String>,
    observations_before: Option<(Target, u64)>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Page {
    #[serde(flatten)]
    pub panel: Panel,
    pub next: Option<PageCursor>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum WorkspacePanel {
    Detached {
        #[serde(rename = "threadId")]
        thread_id: String,
        attached: bool,
        ceiling: Vec<Grant>,
    },
    Attached {
        attached: bool,
        ceiling: Vec<Grant>,
        #[serde(flatten)]
        page: Box<Page>,
    },
}

fn window<'a, T: Clone + 'a, K: Eq>(
    mut newest_first: impl Iterator<Item = &'a T>,
    before: Option<Option<&K>>,
    key: impl Fn(&T) -> K,
    limit: usize,
) -> Result<(Vec<T>, Option<K>), Error> {
    // A cursor with no anchor for this stream means that stream was exhausted.
    match before {
        Some(None) => return Ok((vec![], None)),
        Some(Some(anchor)) if !newest_first.any(|item| &key(item) == anchor) => {
            return Err(Error::StaleCursor)
        }
        _ => {}
    }
    let mut rows: Vec<_> = newest_first.by_ref().take(limit).cloned().collect();
    rows.reverse();
    let next = newest_first.next().and_then(|_| rows.first().map(key));
    Ok((rows, next))
}

impl Registry {
    /// Apply a UI command to the authorized chat. No unfiltered transcript is returned.
    pub fn execute(&mut self, scope: Scope<'_>, command: Command) -> Result<(), Error> {
        let key = scope.key()?;
        let ctx = scope.context;
        if !matches!(command, Command::Disable { .. }) {
            let pin = ctx
                .approved_profile
                .as_ref()
                .ok_or(Error::ProfileMismatch)?;
            if let Some(c) = self.chats.iter().find(|c| c.key == key) {
                if &c.profile != pin {
                    return Err(Error::ProfileMismatch);
                }
            }
        }
        self.apply(ctx, key, command)
    }

    /// Apply a server-side reduction independently of client requests. Never
    /// install a new grant automatically if the ceiling rises again. A revoked
    /// profile disables this attachment; it cannot rebind to another version.
    pub fn narrow(&mut self, scope: Scope<'_>) -> Result<bool, Error> {
        let key = scope.key()?;
        let ctx = scope.context;
        let c = self.chat_mut(&key)?;
        if c.generation != ctx.generation {
            return Err(Error::StaleGeneration);
        }
        let approved = Some(&c.profile) == ctx.approved_profile.as_ref();
        let mut grants = Vec::new();
        if approved {
            for prior in &c.grants {
                if let Some(cap) = ctx.grant_ceiling.iter().find(|g| g.target == prior.target) {
                    let observe = prior.observe && cap.observe;
                    let send = prior.send && cap.send;
                    if observe || send {
                        grants.push(Grant {
                            target: prior.target.clone(),
                            observe,
                            send,
                        });
                    }
                }
            }
        }
        if c.grants == grants && (approved || !c.enabled) {
            return Ok(false);
        }
        c.fence()?;
        c.enabled &= approved;
        c.replace_grants(grants);
        Ok(true)
    }

    // The exact read authorization, independent of projection/attachment
    // history. Preserve first matching key and original failure ordering.
    fn read_attachment(&self, scope: Scope<'_>) -> Result<&Chat, Error> {
        let key = scope.key()?;
        let ctx = scope.context;
        let c = self
            .chats
            .iter()
            .find(|c| c.key == key)
            .ok_or(Error::NotAttached)?;
        if (c.enabled || !c.grants.is_empty()) && ctx.approved_profile.as_ref() != Some(&c.profile)
        {
            return Err(Error::ProfileMismatch);
        }
        check_grants(&c.grants, &ctx.grant_ceiling)?;
        Ok(c)
    }

    /// Validate a latest WorkspacePanel without cloning its rows. This is
    /// not a grant, cursor, attachment or assurance of a future read.
    pub fn validate_latest_workspace(&self, scope: Scope<'_>) -> Result<(), Error> {
        match self.read_attachment(scope) {
            Ok(_) | Err(Error::NotAttached) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Latest or preceding page in chronological display order. Recheck authority
    /// for every page; a cursor is a position, never a capability.
    pub fn read(
        &self,
        scope: Scope<'_>,
        before: Option<&PageCursor>,
        limit: usize,
    ) -> Result<Page, Error> {
        if !(1..=100).contains(&limit) {
            return Err(Error::Invalid);
        }
        let c = self.read_attachment(scope)?;
        if before
            .is_some_and(|p| p.conversation_id != c.conversation_id || p.generation != c.generation)
        {
            return Err(Error::StaleCursor);
        }
        let (history, history_before) = window(
            c.history
                .iter()
                .rev()
                .filter(|m| m.recipient.as_ref().is_none_or(|t| c.can_send(t))),
            before.map(|p| p.history_before.as_ref()),
            |m| m.message_id.clone(),
            limit,
        )?;
        let (observations, observations_before) = window(
            c.recent
                .iter()
                .rev()
                .filter(|e| c.observe_allowed(&e.target)),
            before.map(|p| p.observations_before.as_ref()),
            |e| (e.target.clone(), e.cursor),
            limit,
        )?;
        let next =
            (history_before.is_some() || observations_before.is_some()).then(|| PageCursor {
                conversation_id: c.conversation_id.clone(),
                generation: c.generation,
                history_before,
                observations_before,
            });
        let mut panel = c.header();
        panel.history = history;
        panel.observations = observations;
        Ok(Page { panel, next })
    }

    /// A real, authorized chat without an attachment still has a callable control.
    pub fn workspace(
        &self,
        scope: Scope<'_>,
        before: Option<&PageCursor>,
        limit: usize,
    ) -> Result<WorkspacePanel, Error> {
        let ceiling = scope.context.grant_ceiling.clone();
        match self.read(scope, before, limit) {
            Ok(page) => Ok(WorkspacePanel::Attached {
                attached: true,
                ceiling,
                page: Box::new(page),
            }),
            Err(Error::NotAttached) if before.is_none() => Ok(WorkspacePanel::Detached {
                thread_id: scope.thread_id.to_string(),
                attached: false,
                ceiling,
            }),
            Err(error) => Err(error),
        }
    }
}

impl Chat {
    pub(super) fn replace_grants(&mut self, grants: Vec<Grant>) {
        let visible = |t: &Target| grants.iter().any(|g| g.observe && &g.target == t);
        self.watches.retain(|w| visible(&w.last.target));
        self.recent.retain(|e| visible(&e.target));
        self.grants = grants;
    }
}

#[cfg(test)]
mod latest_validation_tests {
    use super::*;
    use crate::{ProfilePin, Target};
    use serde_json::{json, to_vec, to_value, from_value};

    #[test]
    fn latest_validation_matches_workspace_read_and_never_changes_registry() {
        let mut registry = Registry::default();
        let mut ctx = Context {
            owner_id: "owner".into(), project_id: "project".into(),
            request_id: "attach".into(), generation: 0, at_ms: 0,
            approved_profile: Some(ProfilePin {
                profile_id: "watch".into(), profile_version: 1,
                manifest_digest: "a".repeat(64),
            }),
            grant_ceiling: vec![Grant {
                target: Target { thread_id: "scope%3Aβ".into(), agent_id: "agent".into(), mission_id: None },
                observe: true, send: false,
            }],
        };
        let check = |r: &Registry, c: &Context, thread: &str, expected: Result<(), Error>| {
            let before = to_vec(r).unwrap();
            let scope = Scope { context: c, thread_id: thread };
            assert_eq!(r.workspace(scope, None, 25).map(|_| ()), expected);
            assert_eq!(r.validate_latest_workspace(scope), expected);
            assert_eq!(to_vec(r).unwrap(), before);
        };
        check(&registry, &ctx, "scope%3Aβ", Ok(()));
        registry.execute(Scope { context: &ctx, thread_id: "scope%3Aβ" },
            Command::Attach { thread_id: "scope%3Aβ".into(), profile_id: "watch".into() }).unwrap();
        ctx.generation = 1;
        check(&registry, &ctx, "scope%3Aβ", Ok(()));
        check(&registry, &ctx, "other-thread", Ok(()));
        check(&registry, &ctx, "bad\0", Err(Error::Invalid));
        let profile = ctx.approved_profile.take();
        check(&registry, &ctx, "scope%3Aβ", Err(Error::ProfileMismatch));
        ctx.approved_profile = profile;
        let ceiling = std::mem::take(&mut ctx.grant_ceiling);
        check(&registry, &ctx, "scope%3Aβ", Err(Error::Denied));
        ctx.grant_ceiling = ceiling;
        let mut foreign = to_value(&registry).unwrap();
        foreign["chats"][0]["key"]["ownerId"] = json!("other-owner");
        let foreign: Registry = from_value(foreign).unwrap();
        check(&foreign, &ctx, "scope%3Aβ", Ok(()));
        let mut malformed = to_value(&registry).unwrap();
        let grant = malformed["chats"][0]["grants"][0].clone();
        malformed["chats"][0]["grants"] = json!([grant.clone(), grant]);
        let malformed: Registry = from_value(malformed).unwrap();
        check(&malformed, &ctx, "scope%3Aβ", Err(Error::Invalid));
        let mut disabled = to_value(&registry).unwrap();
        disabled["chats"][0]["enabled"] = json!(false);
        disabled["chats"][0]["grants"] = json!([]);
        let disabled: Registry = from_value(disabled).unwrap();
        ctx.approved_profile = None;
        check(&disabled, &ctx, "scope%3Aβ", Ok(()));
    }
}
