//! One item can produce thousands of small output fragments. Render adjacent
//! bytes as one immutable receipt, without waiting for another line or taking
//! ownership of any other frame in the dispatcher's buffer.
use super::*;

pub(crate) const DELTA: &str = "item/commandExecution/outputDelta";

// Only the known v2 notification has no metadata to lose. A request, future
// field (e.g. stderr tag) or malformed line must go through the main loop.
fn plain(frame: &Value) -> bool {
    frame["method"] == DELTA
        && frame["params"].as_object().is_some_and(|p| p.len() == 4)
        && frame.as_object().is_some_and(|f| {
            f.keys()
                .all(|key| matches!(key.as_str(), "method" | "params" | "jsonrpc"))
        })
}

impl Commands {
    pub(crate) fn output(
        &mut self,
        frame: &Value,
        buffered: &[u8],
        controls: &Receiver<NativeControl>,
    ) -> Result<(String, usize)> {
        let params = &frame["params"];
        let number = self.number(&params["itemId"], "output");
        let delta = params["delta"].as_str().ok_or(INVALID)?;
        let mut body = format!("{number} · {delta}");
        let repeat = self.last_output.as_ref() == Some(&number);
        // A command's first fragment goes straight to the caller.
        if !repeat || number == "unknown" || delta.is_empty() || !plain(frame) {
            self.last_output = Some(number);
            return Ok((receipt("Output", &body), 0));
        }
        let mut used = 0;
        // At most 32 deltas; check Stop before every lookahead.
        for _ in 1..32 {
            if !controls.is_empty() || controls.is_closed() || body.len() >= RECEIPT_LIMIT {
                break;
            }
            let tail = &buffered[used..];
            let Some(end) = tail.iter().position(|b| *b == b'\n') else {
                break;
            };
            let Ok(next_frame) = serde_json::from_slice::<Value>(&tail[..end]) else {
                break;
            };
            let next = &next_frame["params"];
            if !plain(&next_frame)
                || next["threadId"] != params["threadId"]
                || next["turnId"] != params["turnId"]
                || next["itemId"] != params["itemId"]
            {
                break;
            }
            let Some(part) = next["delta"].as_str() else {
                break;
            };
            if part.is_empty() || body.len() + part.len() > RECEIPT_LIMIT {
                break;
            }
            body.push_str(part);
            used += end + 1;
        }
        Ok((receipt("Output", &body), used))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::channel;

    fn frame(data: &str) -> Value {
        json!({"method":DELTA,"params":{"threadId":"thread","turnId":"turn","itemId":"cmd","delta":data}})
    }

    fn active() -> Commands {
        let mut c = Commands::default();
        c.number(&json!("cmd"), "item/started");
        c
    }

    #[test]
    fn adjacent_bytes_are_exact_first_is_immediate_and_bursts_are_bounded() {
        let (_tx, control) = channel(1);
        let mut c = active();
        let a = frame("α\n");
        let b = format!("{}\n", frame("  🌿\n"));
        let tail = format!("{b}{b}{}", frame("incomplete"));
        let render =
            |c: &mut Commands, tail: &str| c.output(&a, tail.as_bytes(), &control).unwrap();
        assert_eq!(render(&mut c, &tail), ("Output\n#1 · α\n".into(), 0));
        assert_eq!(
            render(&mut c, &tail),
            ("Output\n#1 · α\n  🌿\n  🌿\n".into(), 2 * b.len())
        );
        assert_eq!(render(&mut c, &b.repeat(33)).1, 31 * b.len());
        let almost = frame(&"β".repeat((RECEIPT_LIMIT - 8) / 2));
        let (text, used) = c.output(&almost, b.as_bytes(), &control).unwrap();
        assert_eq!(used, 0);
        assert!(!text.contains("[truncated]"));
        let large = frame(&"文".repeat(20_000));
        let (text, used) = c.output(&large, b.as_bytes(), &control).unwrap();
        assert_eq!(used, 0);
        assert!(text.ends_with("\n[truncated]"));
    }

    #[test]
    fn scope_policy_unrecognized_and_control_boundaries_are_not_consumed() {
        let (tx, control) = channel(1);
        let mut c = active();
        let a = frame("x");
        let next = format!("{a}\n");
        let used = |c: &mut Commands, buf: &str| c.output(&a, buf.as_bytes(), &control).unwrap().1;
        assert_eq!(used(&mut c, &next), 0);
        assert_eq!(used(&mut c, &next), next.len());
        let mut barriers = vec![frame(""), json!({"method":"item/completed"}), json!({})];
        for key in ["threadId", "turnId", "itemId", "stream"] {
            let mut f = a.clone();
            f["params"][key] = json!("other");
            barriers.push(f);
        }
        for (key, value) in [
            ("id", json!(2)),
            ("method", json!("item/commandExecution/requestApproval")),
            ("method", json!("item/fileChange/outputDelta")),
            ("id", Value::Null),
        ] {
            let mut f = a.clone();
            f[key] = value;
            barriers.push(f);
        }
        let mut bad = a.clone();
        bad["params"]["delta"] = Value::Null;
        barriers.push(bad);
        for barrier in barriers {
            assert_eq!(used(&mut c, &format!("{barrier}\n{next}")), 0);
        }
        assert_eq!(used(&mut c, &format!("{next}not-json\n{next}")), next.len());
        let mut unknown = Commands::default();
        for _ in 0..2 {
            assert_eq!(used(&mut unknown, &next), 0);
        }
        tx.try_send(NativeControl::Interrupt).unwrap();
        assert_eq!(used(&mut c, &next), 0);
        drop(tx);
        assert_eq!(used(&mut c, &next), 0);
    }
}
