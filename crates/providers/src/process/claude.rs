use super::*;

pub(super) fn configure(command: &mut Command, t: &NativeTurn) -> Result<()> {
    command.args([
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--restricted",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disallowedTools",
        "mcp__*",
        "--permission-mode",
        "dontAsk",
    ]);
    if let Some(id) = &t.resume {
        let binding = crate::Binding {
            provider: Provider::Claude,
            instance_id: String::new(),
            session_id: id.clone(),
            thread_id: String::new(),
        };
        if !crate::protocol::continuable(&binding) {
            return Err("Claude requires a verified session UUID.".into());
        }
        command.args(["--resume", id]);
    }
    if let Some(model) = &t.model {
        command.args(["--model", model]);
    }
    if let Some(effort) = &t.effort {
        command.args(["--effort", effort]);
    }
    Ok(())
}

/// Track only whether this message has delivered actual text. The
/// protocol's existing message_start boundary and nonempty-stream
/// suppression are unchanged; no final-body reconciliation is inferred.
#[derive(Default)]
struct TextProgress {
    streamed: bool,
    saw_text: bool,
}

impl TextProgress {
    fn stream_event(&mut self, event: &Value, emit: &mut Emit<'_>) -> Result<()> {
        if event["type"] == "message_start" {
            self.streamed = false;
        }
        if event["type"] == "content_block_delta" && event["delta"]["type"] == "text_delta" {
            let text = event["delta"]["text"].as_str().ok_or(INVALID)?;
            // An empty delta is not delivered answer text. Do not suppress
            // the following ordinary assistant message or mark it seen.
            if !text.is_empty() {
                self.streamed = true;
                self.saw_text = true;
                emit(NativeEvent::Text(text.into()))?;
            }
        }
        Ok(())
    }

    fn assistant(&mut self, content: &Value, emit: &mut Emit<'_>) -> Result<()> {
        for item in content.as_array().ok_or(INVALID)? {
            if item["type"] == "tool_use" {
                return Err("Claude attempted a disabled tool.".into());
            }
            if !self.streamed && item["type"] == "text" {
                let text = item["text"].as_str().ok_or(INVALID)?;
                // An empty ordinary assistant block is not delivered text.
                // Keep the existing result fallback eligible until real text.
                if !text.is_empty() {
                    self.saw_text = true;
                    emit(NativeEvent::Text(text.into()))?;
                }
            }
        }
        Ok(())
    }

    fn result_fallback(&self, result: &Value, emit: &mut Emit<'_>) -> Result<()> {
        if !self.saw_text {
            emit(NativeEvent::Text(result.as_str().ok_or(INVALID)?.into()))?;
        }
        Ok(())
    }
}

const INPUT_UNCONFIRMED: &str =
    "Claude input write interrupted. Delivery is uncertain. No automatic retry.";

// The pre-send owner fence has already run. Once the initial write is
// admitted, even a cancellation before its flush may leave partial delivery.
// Stop waiting for that single write; the outer runtime still owns reap.
async fn initial_write(
    controls: &mut Receiver<NativeControl>,
    write: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    tokio::select! {
        biased;
        control = controls.recv() => match control {
            Some(NativeControl::Interrupt) | None => Err(INPUT_UNCONFIRMED.into()),
            Some(NativeControl::Decide { .. }) => Err(INVALID.into()),
        },
        result = write => result,
    }
}

pub(super) async fn run(
    t: &NativeTurn,
    pipe: &mut Pipe,
    controls: &mut Receiver<NativeControl>,
    emit: &mut Emit<'_>,
) -> Result<NativeEvent> {
    if !matches!(
        controls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ) {
        return Ok(NativeEvent::Interrupted);
    }
    if !ready_to_send(controls, emit)? {
        return Ok(NativeEvent::Interrupted);
    }
    initial_write(
        controls,
        pipe.write(
            json!({"type":"user","session_id":t.resume.as_deref().unwrap_or(""),
            "parent_tool_use_id":null,"message":{"role":"user","content":t.prompt}}),
        ),
    )
    .await?;
    drop(pipe.input.take());
    emit(NativeEvent::Sent)?;
    let mut session = None::<String>;
    let mut text = TextProgress::default();
    loop {
        let v = tokio::select! {
            biased;
            _=controls.recv()=>return Ok(NativeEvent::Interrupted),
            result=pipe.read()=>result?,
        };
        let kind = v["type"].as_str().ok_or(INVALID)?;
        if kind == "system" && v["subtype"] == "init" {
            let id = identity(&v["session_id"])?;
            let binding = crate::Binding {
                provider: Provider::Claude,
                instance_id: String::new(),
                session_id: id.clone(),
                thread_id: String::new(),
            };
            if session.is_some()
                || !crate::protocol::continuable(&binding)
                || t.resume.as_ref().is_some_and(|prior| prior != &id)
                || !v["tools"].as_array().is_some_and(Vec::is_empty)
                || t.model.as_ref().is_some_and(|model| v["model"] != *model)
            {
                return Err("Claude session, model or tool policy did not match.".into());
            }
            // Verify the complete init evidence before publishing either event.
            let started = identity(&v["uuid"])?;
            emit(NativeEvent::Session(id.clone()))?;
            emit(NativeEvent::Started(started))?;
            session = Some(id);
            continue;
        }
        if kind == "system" || kind == "rate_limit_event" {
            continue;
        }
        if session.as_ref().is_none_or(|id| v["session_id"] != *id) {
            return Err(
                "Claude did not confirm the expected session. Check CLI version and login.".into(),
            );
        }
        match kind {
            "stream_event" => text.stream_event(&v["event"], emit)?,
            "assistant" => text.assistant(&v["message"]["content"], emit)?,
            "result" => {
                let subtype = v["subtype"].as_str().ok_or(INVALID)?;
                let is_error = v["is_error"].as_bool().ok_or(INVALID)?;
                if subtype != "success" || is_error {
                    return Err("Claude turn failed. Check native login, quota and model.".into());
                }
                text.result_fallback(&v["result"], emit)?;
                return Ok(NativeEvent::Completed);
            }
            "control_request" | "tool_progress" => {
                return Err("Claude requested a disabled action.".into())
            }
            _ => {}
        }
    }
}


#[cfg(test)]
mod text_progress_tests {
    use super::*;

    fn delta(text: &str) -> Value {
        json!({"type":"content_block_delta","delta":{"type":"text_delta","text":text}})
    }

    fn answer(text: &str) -> Value {
        json!([{"type":"text","text":text}])
    }

    #[test]
    fn empty_delta_does_not_suppress_ordinary_assistant_text() {
        let mut text = TextProgress::default();
        let mut events = Vec::new();
        {
            let mut emit = |event| {
                events.push(event);
                Ok(())
            };
            text.stream_event(&delta(""), &mut emit).unwrap();
            text.stream_event(&delta(""), &mut emit).unwrap();
            assert!(!text.streamed && !text.saw_text);
            text.assistant(&answer("OK 字"), &mut emit).unwrap();
        }
        assert!(!text.streamed && text.saw_text);
        assert_eq!(events, [NativeEvent::Text("OK 字".into())]);
    }

    #[test]
    fn empty_ordinary_assistant_preserves_exact_success_result_fallback() {
        let mut text = TextProgress::default();
        let mut events = Vec::new();
        {
            let mut emit = |event| {
                events.push(event);
                Ok(())
            };
            text.assistant(&answer(""), &mut emit).unwrap();
            text.assistant(&answer(""), &mut emit).unwrap();
            assert!(!text.streamed && !text.saw_text);
            text.result_fallback(&json!("OK 字"), &mut emit).unwrap();
        }
        assert_eq!(events, [NativeEvent::Text("OK 字".into())]);
    }

    #[test]
    fn ordinary_nonempty_text_prevents_duplicate_result_and_validation_is_unchanged() {
        let mut text = TextProgress::default();
        let mut fresh = TextProgress::default();
        let mut events = Vec::new();
        {
            let mut emit = |event| {
                events.push(event);
                Ok(())
            };
            text.assistant(
                &json!([{"type":"text","text":""},
                        {"type":"text","text":"body β"},
                        {"type":"text","text":""}]),
                &mut emit,
            ).unwrap();
            assert!(!text.streamed && text.saw_text);
            text.result_fallback(&json!("body β"), &mut emit).unwrap();
            // Once real text was delivered, the existing fallback did not
            // inspect or duplicate any terminal result value.
            text.result_fallback(&Value::Null, &mut emit).unwrap();

            assert_eq!(
                fresh.assistant(&json!([{"type":"text","text":null}]), &mut emit),
                Err(INVALID.into())
            );
            assert!(!fresh.streamed && !fresh.saw_text);
            assert_eq!(fresh.result_fallback(&Value::Null, &mut emit), Err(INVALID.into()));
        }
        assert_eq!(events, [NativeEvent::Text("body β".into())]);
    }

    #[test]
    fn nonempty_stream_suppression_and_message_start_reset_are_preserved() {
        let mut text = TextProgress::default();
        let mut events = Vec::new();
        {
            let mut emit = |event| {
                events.push(event);
                Ok(())
            };
            text.stream_event(&delta("OK "), &mut emit).unwrap();
            text.stream_event(&delta(""), &mut emit).unwrap();
            assert!(text.streamed && text.saw_text);
            text.stream_event(&delta("字"), &mut emit).unwrap();
            // The existing equal-stream fixture remains nonduplicating.
            text.assistant(&answer("OK 字"), &mut emit).unwrap();
            text.stream_event(&json!({"type":"message_start"}), &mut emit)
                .unwrap();
            text.stream_event(&delta(""), &mut emit).unwrap();
            assert!(!text.streamed && text.saw_text);
            // A separate unstreamed assistant message is not suppressed.
            text.assistant(&answer("next"), &mut emit).unwrap();
        }
        assert_eq!(
            events,
            [
                NativeEvent::Text("OK ".into()),
                NativeEvent::Text("字".into()),
                NativeEvent::Text("next".into())
            ]
        );
    }

    #[test]
    fn malformed_delta_and_disabled_tool_keep_existing_errors() {
        let mut text = TextProgress::default();
        let mut events = Vec::new();
        {
            let mut emit = |event| {
                events.push(event);
                Ok(())
            };
            for invalid in [Value::Null, json!(0), json!({"text":""})] {
                let mut event = delta("");
                event["delta"]["text"] = invalid;
                assert!(text.stream_event(&event, &mut emit).is_err());
            }
            assert!(!text.streamed && !text.saw_text);
            assert_eq!(
                text.assistant(&json!([{"type":"tool_use"}]), &mut emit),
                Err("Claude attempted a disabled tool.".into())
            );
            assert!(!text.saw_text);
            // A disabled tool remains an error even after actual text.
            text.stream_event(&delta("partial"), &mut emit).unwrap();
            assert_eq!(
                text.assistant(&json!([{"type":"tool_use"}]), &mut emit),
                Err("Claude attempted a disabled tool.".into())
            );
            assert!(text.streamed && text.saw_text);
        }
        assert_eq!(events, [NativeEvent::Text("partial".into())]);
    }
}

#[cfg(test)]
mod initial_write_tests {
    use super::*;
    use std::{cell::Cell, future::poll_fn, task::Poll};
    use tokio::sync::mpsc::channel;

    // A transport-independent stalled write model, not a child process or
    // proof that the provider observed or acted on any bytes.
    struct DropFlag<'a>(&'a Cell<bool>);

    impl Drop for DropFlag<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[tokio::test]
    async fn stop_after_initial_write_poll_drops_wait_with_unconfirmed_delivery() {
        let (tx, mut controls) = channel(1);
        let polls = Cell::new(0);
        let dropped = Cell::new(false);
        let write = async {
            let _guard = DropFlag(&dropped);
            poll_fn(|_| {
                polls.set(polls.get() + 1);
                if polls.get() == 1 {
                    assert!(tx.try_send(NativeControl::Interrupt).is_ok());
                }
                Poll::<Result<()>>::Pending
            })
            .await
        };
        let outcome = timeout(Duration::from_secs(2), initial_write(&mut controls, write))
            .await
            .expect("Stop must not wait for the unresolved write");
        assert_eq!(outcome, Err(INPUT_UNCONFIRMED.into()));
        assert_eq!(polls.get(), 1);
        assert!(dropped.get());
    }

    #[tokio::test]
    async fn control_close_during_initial_write_keeps_delivery_uncertain() {
        let (tx, mut controls) = channel::<NativeControl>(1);
        let mut tx = Some(tx);
        let polls = Cell::new(0);
        let dropped = Cell::new(false);
        let write = async {
            let _guard = DropFlag(&dropped);
            poll_fn(|_| {
                polls.set(polls.get() + 1);
                drop(tx.take());
                Poll::<Result<()>>::Pending
            })
            .await
        };
        let outcome = timeout(Duration::from_secs(2), initial_write(&mut controls, write))
            .await
            .expect("Control close must not wait for the unresolved write");
        assert_eq!(outcome, Err(INPUT_UNCONFIRMED.into()));
        assert_eq!(polls.get(), 1);
        assert!(dropped.get());
    }

    #[tokio::test]
    async fn admitted_initial_write_success_and_io_failure_are_not_retried() {
        let (tx, mut controls) = channel::<NativeControl>(1);
        let calls = Cell::new(0);
        let success = async {
            calls.set(calls.get() + 1);
            Ok(())
        };
        assert_eq!(initial_write(&mut controls, success).await, Ok(()));
        let failure = async {
            calls.set(calls.get() + 1);
            Err(DISCONNECTED.into())
        };
        assert_eq!(
            initial_write(&mut controls, failure).await,
            Err(DISCONNECTED.into())
        );
        assert_eq!(calls.get(), 2);
        drop(tx);
    }

    #[tokio::test]
    async fn queued_initial_write_controls_win_without_polling_transport() {
        for (control, reason) in [
            (NativeControl::Interrupt, INPUT_UNCONFIRMED),
            (
                NativeControl::Decide {
                    id: "unexpected".into(),
                    allow: true,
                },
                INVALID,
            ),
        ] {
            let (tx, mut controls) = channel(1);
            assert!(tx.try_send(control).is_ok());
            let polled = Cell::new(false);
            let write = async {
                polled.set(true);
                Ok(())
            };
            assert_eq!(
                initial_write(&mut controls, write).await,
                Err(reason.into())
            );
            assert!(!polled.get());
            drop(tx);
        }
    }
}
