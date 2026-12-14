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
    pipe.write(
        json!({"type":"user","session_id":t.resume.as_deref().unwrap_or(""),
        "parent_tool_use_id":null,"message":{"role":"user","content":t.prompt}}),
    )
    .await?;
    drop(pipe.input.take());
    emit(NativeEvent::Sent)?;
    let mut session = None::<String>;
    let mut streamed = false;
    let mut saw_text = false;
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
            emit(NativeEvent::Session(id.clone()))?;
            emit(NativeEvent::Started(identity(&v["uuid"])?))?;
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
            "stream_event" => {
                let event = &v["event"];
                if event["type"] == "message_start" {
                    streamed = false;
                }
                if event["type"] == "content_block_delta" && event["delta"]["type"] == "text_delta"
                {
                    streamed = true;
                    saw_text = true;
                    emit(NativeEvent::Text(
                        event["delta"]["text"].as_str().ok_or(INVALID)?.into(),
                    ))?;
                }
            }
            "assistant" => {
                for item in v["message"]["content"].as_array().ok_or(INVALID)? {
                    if item["type"] == "tool_use" {
                        return Err("Claude attempted a disabled tool.".into());
                    }
                    if !streamed && item["type"] == "text" {
                        saw_text = true;
                        emit(NativeEvent::Text(
                            item["text"].as_str().ok_or(INVALID)?.into(),
                        ))?;
                    }
                }
            }
            "result" => {
                if v["subtype"] != "success" || v["is_error"] != false {
                    return Err("Claude turn failed. Check native login, quota and model.".into());
                }
                if !saw_text {
                    emit(NativeEvent::Text(
                        v["result"].as_str().ok_or(INVALID)?.into(),
                    ))?;
                }
                return Ok(NativeEvent::Completed);
            }
            "control_request" | "tool_progress" => {
                return Err("Claude requested a disabled action.".into())
            }
            _ => {}
        }
    }
}
