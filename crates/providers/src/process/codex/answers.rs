//! Reconcile ordinary, direct Codex answers only, after native thread and
//! turn correlation. A final frame can repeat the stream or provide its
//! missing tail. Never splice across another item, grant, or output.
use super::*;
use sha2::{Digest, Sha256};

const LIMIT: usize = 2048;
type Key = [u8; 32];

enum Seen {
    Other,
    Answer {
        bytes: usize,
        hash: Sha256,
        done: bool,
    },
}

/// Keep bounded per-item evidence, not another copy of the transcript.
/// Item keys and delivery hashes live for this turn only.
#[derive(Default)]
pub(super) struct Answers {
    seen: HashMap<Key, Seen>,
    active: Option<Key>,
}

impl Answers {
    fn reserve(&self, key: &Key) -> Result<()> {
        if self.seen.len() >= LIMIT && !self.seen.contains_key(key) {
            return Err(INVALID.into());
        }
        Ok(())
    }

    pub(super) fn boundary(&mut self, id: Option<&str>) -> Result<()> {
        self.active = None;
        if let Some(id) = id {
            let key = Sha256::digest(id).into();
            self.reserve(&key)?;
            if !matches!(self.seen.entry(key).or_insert(Seen::Other), Seen::Other) {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    /// v2 may carry the missing end of an item only in the terminal
    /// snapshot. Never infer a full view from the default, replay prior
    /// items, or create an answer solely from that snapshot.
    pub(super) fn terminal<'a>(&mut self, frame: &'a Value) -> Result<&'a str> {
        let p = &frame["params"];
        let turn = &p["turn"];
        let Some([item]) = turn["items"].as_array().map(Vec::as_slice) else {
            return Ok("");
        };
        if frame["method"] != "turn/completed"
            || turn["itemsView"] != "full"
            || turn["status"] != "completed"
            || !turn["error"].is_null()
            || item["type"] != "agentMessage"
            || item["phase"] != "final_answer"
            || p.get("item").is_some()
            || p.get("turnId").is_some_and(|id| id != &turn["id"])
            || turn.get("threadId").is_some_and(|id| id != &p["threadId"])
        {
            return Ok("");
        }
        let Some(id) = item["id"].as_str().filter(|id| valid(id)) else {
            return Ok("");
        };
        let key = Sha256::digest(id).into();
        let Some(Seen::Answer {
            bytes, done: false, ..
        }) = self.seen.get(&key)
        else {
            return Ok("");
        };
        if self.active != Some(key) || *bytes == 0 {
            return Ok("");
        }
        let prefix = item["text"]
            .as_str()
            .and_then(|s| s.get(..*bytes))
            .ok_or(INVALID)?;
        if prefix.trim().is_empty() {
            return Ok("");
        }
        self.deliver(frame, item, &turn["id"], id, true)
    }

    /// The caller already checked thread and turn, and excluded stop.
    pub(super) fn text<'a>(
        &mut self,
        frame: &'a Value,
        id: &str,
        acknowledged: bool,
    ) -> Result<&'a str> {
        let p = &frame["params"];
        self.deliver(frame, &p["item"], &p["turnId"], id, acknowledged)
    }

    fn deliver<'a>(
        &mut self,
        frame: &'a Value,
        item: &'a Value,
        turn_id: &Value,
        id: &str,
        acknowledged: bool,
    ) -> Result<&'a str> {
        let p = &frame["params"];
        let delta = frame["method"] == "item/agentMessage/delta";
        let phase = &item["phase"];
        let moderation = &item["moderation"];
        if frame.get("id").is_some()
            || frame.get("error").is_some()
            || frame.get("result").is_some()
            || !p["error"].is_null()
            || !item["error"].is_null()
            || delta && (p.get("item").is_some() || p.get("status").is_some())
            || !delta && p.get("delta").is_some()
            || p.get("itemId").is_some_and(|i| i != id)
            || item.get("id").is_some_and(|i| i != id)
            || item.get("threadId").is_some_and(|i| i != &p["threadId"])
            || item.get("turnId").is_some_and(|i| i != turn_id)
            || !item["delivery"].is_null()
            || !item["questions"].is_null()
            || !phase.is_null()
                && !matches!(
                    phase.as_str(),
                    Some("commentary" | "partial_answer" | "final_answer")
                )
            || !moderation.is_null()
                && (moderation["moderated"] != false || !moderation["display"].is_null())
        {
            return Err(INVALID.into());
        }
        // Empty notifications neither claim an item nor retire an
        // already delivered final. They add no transcript events.
        if delta && p["delta"] == "" {
            return Ok("");
        }
        let key = Sha256::digest(id).into();
        self.reserve(&key)?;
        if frame["method"] == "item/started" {
            if self.seen.contains_key(&key) {
                return Err(INVALID.into());
            }
            self.active = None;
        }
        let Seen::Answer { bytes, hash, done } =
            self.seen.entry(key).or_insert_with(|| Seen::Answer {
                bytes: 0,
                hash: Sha256::new(),
                done: false,
            })
        else {
            return Err(INVALID.into());
        };
        let piece = match frame["method"].as_str() {
            Some("item/started") => return Ok(""),
            Some("item/agentMessage/delta") if !*done => p["delta"].as_str().ok_or(INVALID)?,
            Some("item/completed" | "turn/completed") => {
                let full = item["text"].as_str().ok_or(INVALID)?;
                let prefix = full.get(..*bytes).ok_or(INVALID)?;
                let rest = &full[*bytes..];
                if [p, item]
                    .iter()
                    .any(|f| f.get("status").is_some_and(|s| s != "completed"))
                    || hash.clone().finalize() != Sha256::digest(prefix)
                    || !rest.is_empty() && (!acknowledged || *done)
                {
                    return Err(INVALID.into());
                }
                *done = true;
                rest
            }
            _ => return Err(INVALID.into()),
        };
        if !piece.is_empty() {
            if *bytes > 0 && self.active != Some(key) {
                return Err(INVALID.into());
            }
            self.active = Some(key);
            *bytes = bytes.checked_add(piece.len()).ok_or(INVALID)?;
            hash.update(piece);
        }
        Ok(piece)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn final_frame(text: &str) -> Value {
        json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn",
            "item":{"type":"agentMessage","id":"a","text":text,"phase":"final_answer"}}})
    }

    fn partial(text: &str) -> Answers {
        let mut a = Answers::default();
        let frame =
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":text}});
        assert_eq!(a.text(&frame, "a", true).unwrap(), text);
        a
    }

    #[test]
    fn terminal_full_snapshot_only_closes_the_visible_unfinished_item() {
        let frame = json!({"method":"turn/completed","params":{"threadId":"t","turn":{
        "id":"turn","status":"completed","itemsView":"full","items":[{
            "id":"a","type":"agentMessage","phase":"final_answer","text":"hello β"
        }]}}});
        let mut active = partial("hello");
        assert_eq!(active.terminal(&frame).unwrap(), " β");
        assert_eq!(active.terminal(&frame).unwrap(), "");
        assert_eq!(Answers::default().terminal(&frame).unwrap(), "");
        assert_eq!(partial("").terminal(&frame).unwrap(), "");
        let mut prior = partial("hello");
        prior.boundary(Some("activity")).unwrap();
        assert_eq!(prior.terminal(&frame).unwrap(), "");
        assert!(partial("changed").terminal(&frame).is_err());
        for (path, value) in [
            ("/params/turn/itemsView", json!("summary")),
            ("/params/turn/itemsView", json!("notLoaded")),
            ("/params/turn/itemsView", Value::Null),
            ("/params/turn/status", json!("interrupted")),
            ("/params/turn/items/0/type", json!("reasoning")),
            ("/params/turn/items/0/phase", json!("commentary")),
            ("/params/turn/items/0/id", json!("other")),
        ] {
            let mut altered = frame.clone();
            *altered.pointer_mut(path).unwrap() = value;
            assert_eq!(partial("hello").terminal(&altered).unwrap(), "");
        }
        let mut mixed = frame.clone();
        mixed["params"]["turn"]["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"fileChange"}));
        assert_eq!(partial("hello").terminal(&mixed).unwrap(), "");
        let mut hidden = frame.clone();
        hidden["params"]["turn"]["items"][0]["moderation"] = json!({"moderated":true});
        assert!(partial("hello").terminal(&hidden).is_err());
    }

    #[test]
    fn no_recovery_from_conflicting_frames_or_unknown_delivery() {
        let message = final_frame("a β");
        for (path, value) in [
            ("/params/item/moderation", json!({"moderated":true})),
            (
                "/params/item/moderation",
                json!({"moderated":false,"display":{"mode":"hide"}}),
            ),
            ("/params/item/delivery", json!("async")),
            ("/params/item/questions", json!([])),
            ("/params/delta", json!("unexpected")),
            ("/params/item/phase", json!("unknown")),
            ("/params/item/status", json!("failed")),
            ("/params/item/threadId", json!("foreign")),
            ("/params/item/turnId", json!("prior")),
            ("/params/itemId", json!("other")),
            ("/id", Value::Null),
            ("/error", json!({})),
            ("/result", json!({})),
        ] {
            let mut frame = message.clone();
            let (parent, key) = path.rsplit_once('/').unwrap();
            frame.pointer_mut(parent).unwrap()[key] = value;
            assert!(partial("a").text(&frame, "a", true).is_err(), "{path}");
        }
        assert!(partial("a").text(&message, "a", false).is_err());
        assert!(partial("a β!").text(&message, "a", true).is_err());
        assert!(partial("a b").text(&message, "a", true).is_err()); // Mid-codepoint prefix.
        assert!(partial("a").boundary(Some("a")).is_err());
        let mut stream = partial("a");
        assert_eq!(stream.text(&message, "a", true).unwrap(), " β");
        assert_eq!(stream.text(&message, "a", true).unwrap(), "");
        assert!(stream.text(&final_frame("a β!"), "a", true).is_err());
        let empty = json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":""}});
        assert_eq!(stream.text(&empty, "a", true).unwrap(), "");
    }

    #[test]
    fn item_limit_is_bounded_and_does_not_evict_completion_proof() {
        let mut a = partial("a");
        let frame = final_frame("a");
        assert_eq!(a.text(&frame, "a", true).unwrap(), "");
        for i in 1..LIMIT {
            a.boundary(Some(&i.to_string())).unwrap();
        }
        assert!(a.boundary(Some("extra")).is_err());
        assert_eq!(a.text(&frame, "a", true).unwrap(), "");
    }
}
