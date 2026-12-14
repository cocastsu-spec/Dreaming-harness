use super::{valid, Chat, ChatKey, Context, Error, ProfilePin, Registry, Target};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Author {
    Operator,
    Supervisor,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    Queued,
    Admitted,
    Delivered,
    Consumed,
    Replied,
    Cancelling,
    Cancelled,
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub message_id: String,
    pub generation: u64,
    pub author: Author,
    pub at_ms: u64,
    pub text: String,
    pub recipient: Option<Target>,
    pub reply_to: Option<String>,
    pub state: Delivery,
}

/// The runtime persists this with the admission and revalidates the generation
/// under its send fence. Provider binding belongs to the common provider worker.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Effect {
    pub conversation_id: String,
    pub profile: ProfilePin,
    pub message: Message,
}

impl Chat {
    pub(super) fn queue(
        &mut self,
        ctx: &Context,
        recipient: Option<&Target>,
        text: &str,
    ) -> Result<(), Error> {
        self.active(ctx.generation)?;
        if ctx.approved_profile.as_ref() != Some(&self.profile) {
            return Err(Error::ProfileMismatch);
        }
        if recipient.is_some_and(|t| !self.can_send(t)) {
            return Err(Error::Denied);
        }
        if text.trim().is_empty() || text.len() > 65536 {
            return Err(Error::Invalid);
        }
        if self.history.iter().any(|m| m.message_id == ctx.request_id) {
            return Err(Error::Conflict);
        }
        self.history.push(Message {
            message_id: ctx.request_id.clone(),
            generation: self.generation,
            at_ms: ctx.at_ms,
            author: if recipient.is_none() {
                Author::Operator
            } else {
                Author::Supervisor
            },
            text: text.to_owned(),
            recipient: recipient.cloned(),
            reply_to: None,
            state: Delivery::Queued,
        });
        Ok(())
    }

    pub(super) fn fence_pending(&mut self) {
        use Delivery::*;
        for msg in &mut self.history {
            msg.state = match msg.state {
                Queued => Cancelled,
                Admitted | Delivered | Consumed | Uncertain
                    if msg.reply_to.is_none() && msg.recipient.is_none() =>
                {
                    Cancelling
                }
                Admitted => Uncertain,
                s => s,
            };
        }
    }

    fn outbound(&mut self, id: &str, generation: u64) -> Result<&mut Message, Error> {
        self.history
            .iter_mut()
            .find(|m| m.message_id == id && m.generation == generation && m.reply_to.is_none())
            .ok_or(Error::UnknownMessage)
    }
}

impl Registry {
    /// At most one admission per intent. A previously admitted operation found
    /// during recovery must reconcile; it must never be submitted by this method again.
    pub fn admit(
        &mut self,
        ctx: &Context,
        thread_id: &str,
        message_id: &str,
    ) -> Result<Effect, Error> {
        let key = ChatKey {
            owner_id: ctx.owner_id.clone(),
            project_id: ctx.project_id.clone(),
            thread_id: thread_id.to_owned(),
        };
        let c = self.chat_mut(&key)?;
        c.active(ctx.generation)?;
        if ctx.approved_profile.as_ref() != Some(&c.profile) {
            return Err(Error::ProfileMismatch);
        }
        super::check_grants(&c.grants, &ctx.grant_ceiling)?;
        if c.history.iter().any(|m| m.state == Delivery::Cancelling) {
            return Err(Error::Draining);
        }
        let message = c.outbound(message_id, ctx.generation)?;
        if message.state != Delivery::Queued {
            return Err(Error::InvalidTransition);
        }
        message.state = Delivery::Admitted;
        let message = message.clone();
        Ok(Effect {
            conversation_id: c.conversation_id.clone(),
            profile: c.profile.clone(),
            message,
        })
    }

    pub fn receipt(
        &mut self,
        key: &ChatKey,
        generation: u64,
        id: &str,
        recipient: Option<&Target>,
        next: Delivery,
    ) -> Result<(), Error> {
        use Delivery::*;
        let c = self.chat_mut(key)?;
        c.active(generation)?;
        let msg = c.outbound(id, generation)?;
        if msg.recipient.as_ref() != recipient {
            return Err(Error::Denied);
        }
        if !matches!(
            (msg.state, next),
            (Admitted, Delivered | Uncertain)
                | (Delivered, Consumed)
                | (Uncertain, Delivered | Cancelled)
        ) {
            return Err(Error::InvalidTransition);
        }
        msg.state = next;
        Ok(())
    }

    /// Accept only the exact reply to an admitted question or peer delivery.
    /// Identity, scope and current provider binding are checked by the receipt worker.
    pub fn reply(
        &mut self,
        key: &ChatKey,
        generation: u64,
        parent_id: &str,
        source: Option<&Target>,
        reply: Reply,
    ) -> Result<(), Error> {
        let c = self.chat_mut(key)?;
        c.active(generation)?;
        if !valid(&reply.message_id) || reply.text.trim().is_empty() || reply.text.len() > 65536 {
            return Err(Error::Invalid);
        }
        if c.history.iter().any(|m| m.message_id == reply.message_id) {
            return Err(Error::Conflict);
        }
        let parent = c.outbound(parent_id, generation)?;
        if parent.recipient.as_ref() != source {
            return Err(Error::Denied);
        }
        if !matches!(parent.state, Delivery::Delivered | Delivery::Consumed) {
            return Err(Error::InvalidTransition);
        }
        parent.state = Delivery::Replied;
        c.history.push(Message {
            message_id: reply.message_id,
            generation,
            at_ms: reply.at_ms,
            author: if source.is_some() {
                Author::Agent
            } else {
                Author::Supervisor
            },
            text: reply.text,
            recipient: source.cloned(),
            reply_to: Some(parent_id.to_owned()),
            state: Delivery::Delivered,
        });
        Ok(())
    }

    /// Only local Supervisor turns, never peer work, are returned for interrupt.
    pub fn pending_cancellation(&self, key: &ChatKey) -> Result<Vec<(u64, String)>, Error> {
        let c = self
            .chats
            .iter()
            .find(|c| &c.key == key)
            .ok_or(Error::NotAttached)?;
        Ok(c.history
            .iter()
            .filter(|m| m.state == Delivery::Cancelling)
            .map(|m| (m.generation, m.message_id.clone()))
            .collect())
    }

    /// Only call on a confirmed quiescence receipt for this exact Supervisor turn.
    pub fn confirm_cancelled(
        &mut self,
        key: &ChatKey,
        generation: u64,
        id: &str,
    ) -> Result<(), Error> {
        let msg = self.chat_mut(key)?.outbound(id, generation)?;
        if msg.state != Delivery::Cancelling || msg.recipient.is_some() {
            return Err(Error::InvalidTransition);
        }
        msg.state = Delivery::Cancelled;
        Ok(())
    }
}

pub struct Reply {
    pub message_id: String,
    pub at_ms: u64,
    pub text: String,
}
