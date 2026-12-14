use super::{valid, ChatKey, Error, Registry, Target};
use serde::{Deserialize, Serialize};

/// Runtime-confirmed facts only. Dereference sourceId via the original scoped
/// transcript; don't copy tool output, hidden reasoning or secrets here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Activity {
    Chat,
    ToolCall,
    ToolResult,
    FileRead,
    FileWrite,
    Task,
    /// Local SLP lifecycle snapshot. Not a provider transcript or a tool event.
    MissionStatus,
    Worktree,
    Active,
    Progress,
    WaitingForHuman,
    WaitingForReview,
    WaitingForResource,
    Approval,
    Idle,
    StaleDependency,
    ConflictingAssignment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub target: Target,
    pub cursor: u64,
    pub source_id: String,
    pub at_ms: u64,
    pub kind: Activity,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Watch {
    pub last: Observation,
    pub active_since: Option<u64>,
    alarm: Option<Observation>,
}

impl Watch {
    pub(super) fn disarm(&mut self) {
        self.active_since = None;
        self.alarm = None;
    }
    fn update(&mut self, event: Observation) {
        use Activity::*;
        match event.kind {
            // A heartbeat advances the source cursor, not the progress clock.
            // Keep this latch even after the one-shot incident has fired.
            Active if self.active_since.is_some() => {}
            Active | Progress => {
                self.active_since = Some(event.at_ms);
                self.alarm = Some(event.clone());
            }
            Approval | WaitingForHuman | WaitingForReview | WaitingForResource | Idle => {
                self.active_since = None;
                self.alarm = None;
            }
            StaleDependency | ConflictingAssignment => {
                self.active_since = None;
                self.alarm = Some(event.clone());
            }
            _ => {}
        }
        self.last = event;
    }
}

impl Registry {
    /// For a trusted, ordered per-target event stream, not a browser command.
    /// Return false on exact replay and never advance on denied events.
    pub fn observe(
        &mut self,
        key: &ChatKey,
        generation: u64,
        event: Observation,
    ) -> Result<bool, Error> {
        let c = self.chat_mut(key)?;
        c.active(generation)?;
        if !c.observe_allowed(&event.target) {
            return Err(Error::Denied);
        }
        if !valid(&event.source_id) || event.cursor == 0 {
            return Err(Error::Invalid);
        }
        match c.watches.iter_mut().find(|w| w.last.target == event.target) {
            Some(w) if w.last == event => return Ok(false),
            Some(w) if event.cursor <= w.last.cursor => return Err(Error::StaleCursor),
            Some(w) => w.update(event.clone()),
            None => {
                let mut watch = Watch {
                    last: event.clone(),
                    active_since: None,
                    alarm: None,
                };
                watch.update(event.clone());
                c.watches.push(watch);
            }
        }
        if c.recent.len() >= 256 {
            c.recent.pop_front();
        }
        c.recent.push_back(event);
        Ok(true)
    }

    pub fn cursor(&self, key: &ChatKey, generation: u64, target: &Target) -> Result<u64, Error> {
        let c = self
            .chats
            .iter()
            .find(|c| &c.key == key)
            .ok_or(Error::NotAttached)?;
        c.active(generation)?;
        if !c.observe_allowed(target) {
            return Err(Error::Denied);
        }
        Ok(c.watches
            .iter()
            .find(|w| &w.last.target == target)
            .map_or(0, |w| w.last.cursor))
    }

    /// Consume each due observation once in the owner transaction alongside the
    /// incident outbox insert. Triggers are opt-in, not periodic model polling.
    pub fn due(
        &mut self,
        key: &ChatKey,
        generation: u64,
        now_ms: u64,
    ) -> Result<Vec<Observation>, Error> {
        let c = self.chat_mut(key)?;
        c.active(generation)?;
        let Some(threshold) = c.stall_ms else {
            return Ok(Vec::new());
        };
        Ok(c.watches
            .iter_mut()
            .filter_map(|w| {
                let alarm = w.alarm.as_ref()?;
                if matches!(alarm.kind, Activity::Active | Activity::Progress)
                    && (now_ms.checked_sub(w.active_since?)? < threshold)
                {
                    return None;
                }
                w.alarm.take()
            })
            .collect())
    }
}
