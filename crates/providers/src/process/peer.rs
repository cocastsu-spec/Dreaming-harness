//! One explicitly pinned external harness, authenticated by an inherited private
//! pipe. There is no socket, shell, discovery or client-supplied executable.
use super::*;
use crate::{bridge::MAX_FRAME, Binding, Endpoint};

// Bound the original wire line, including its terminating LF, exactly
// like the synchronous PeerBridge reader. Never normalize the record
// through JSON Value: duplicate fields and original byte lengths must
// reach (or be rejected before) the typed host decoder unchanged.
async fn read_raw_peer_frame(input: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Vec<u8>> {
    let mut frame = Vec::new();
    loop {
        let chunk = input.fill_buf().await.map_err(|_| DISCONNECTED)?;
        if chunk.is_empty() {
            return Err(if frame.is_empty() { DISCONNECTED } else { INVALID }.into());
        }
        let newline = chunk.iter().position(|&byte| byte == b'\n');
        let consumed = newline.map_or(chunk.len(), |n| n + 1);
        // Account for the LF before adding any bytes. An unterminated
        // prefix already at the limit cannot ever become an admissible line.
        let remaining = MAX_FRAME - frame.len() as u64;
        if consumed as u64 > remaining || newline.is_none() && consumed as u64 == remaining {
            return Err(INVALID.into());
        }
        frame.extend_from_slice(&chunk[..newline.unwrap_or(consumed)]);
        input.consume(consumed);
        if newline.is_some() {
            return Ok(frame);
        }
    }
}

#[derive(Clone)]
pub struct Peer {
    pin: Arc<Pin>,
    endpoint: Endpoint,
}
impl Peer {
    pub fn from_env(project: &str, data: &Path) -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("DREAMING_PEER_BIN")?);
        if !path.is_absolute() || path.symlink_metadata().ok()?.file_type().is_symlink() {
            return None;
        }
        let path = path.canonicalize().ok()?;
        if path.starts_with(project) || path.starts_with(data) {
            return None;
        }
        let origin = std::env::var("DREAMING_PEER_ID")
            .ok()
            .filter(|v| valid(v))?;
        let session_id = std::env::var("DREAMING_PEER_SESSION")
            .ok()
            .filter(|v| valid(v))?;
        let provider = match std::env::var("DREAMING_PEER_PROVIDER").ok()?.as_str() {
            "codex" => Provider::Codex,
            "claude" => Provider::Claude,
            _ => return None,
        };
        let stamp = executable(&path)?;
        Some(Self {
            pin: Arc::new(Pin {
                path,
                stamp,
                verification: None,
            }),
            endpoint: Endpoint {
                actor: "external".into(),
                generation: 1,
                binding: Binding {
                    provider,
                    instance_id: origin.clone(),
                    thread_id: session_id.clone(),
                    session_id,
                },
                link_origin: Some(origin),
            },
        })
    }
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
    pub fn available(&self) -> bool {
        executable(&self.pin.path).as_ref() == Some(&self.pin.stamp)
    }

    /// Exactly one negotiated offer, two remote receipts and one correlated
    /// reply. The caller validates each frame and commits before acknowledging.
    pub async fn exchange(
        &self,
        project: &Path,
        data: &Path,
        mut handle: impl FnMut(usize, &[u8]) -> Result<Vec<Vec<u8>>> + Send,
    ) -> Result<()> {
        if !self.available() {
            return Err("Pinned peer unavailable.".into());
        }
        // Give this offer its own disposable cwd. A peer interrupted before
        // the first receipt must not leave unknown files in the owner store.
        let scratch = scratch::Scratch::peer(project, data, &self.pin.path)?;
        let mut command = Command::new(&self.pin.path);
        command
            .arg("--dreaming-peer-stdio")
            .current_dir(scratch.path())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        tree::configure(&mut command);
        let mut child = command
            .spawn()
            .map_err(|_| "External harness did not start.")?;
        let tree = tree::attach(&child).map_err(|_| "Peer process ownership unavailable.")?;
        let mut pipe = Pipe {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().ok_or(DISCONNECTED)?),
            partial: vec![],
        };
        let exchange = async {
            for index in 0..4 {
                let frame = read_raw_peer_frame(&mut pipe.output).await?;
                for reply in handle(index, &frame)? {
                    let input = pipe.input.as_mut().ok_or(DISCONNECTED)?;
                    input.write_all(&reply).await.map_err(|_| DISCONNECTED)?;
                    input.flush().await.map_err(|_| DISCONNECTED)?;
                }
            }
            Ok(())
        };
        let result = timeout(Duration::from_secs(90), exchange).await;
        drop(pipe);
        drop(tree);
        reap(&mut child).await?;
        result.map_err(|_| "External harness deadline expired.".to_string())?
    }
}


#[cfg(test)]
mod raw_frame_tests {
    use super::*;
    use crate::{
        bridge::{read_peer_frame, Capabilities, PeerAccess, PeerBridge},
        Activity, Grant, Mailbox, Message, Payload, ProviderError, Route, Stage,
    };

    const HELLO: &[u8] =
        br#"{"protocol":"dreaming-peer/1","capabilities":{"publish":true,"receive":true,"report_consumption":true}}"#;

    fn endpoint(actor: &str, origin: Option<&str>) -> Endpoint {
        Endpoint {
            actor: actor.into(),
            generation: 1,
            binding: Binding {
                provider: Provider::Codex,
                instance_id: format!("instance-{actor}"),
                session_id: format!("session-{actor}"),
                thread_id: format!("thread-{actor}"),
            },
            link_origin: origin.map(str::to_owned),
        }
    }

    fn access() -> PeerAccess {
        PeerAccess {
            owner_id: "fixture-owner".into(),
            channel_id: "fixture-channel".into(),
            origin: "fixture-origin".into(),
            inbound: Route {
                sender: endpoint("external", Some("fixture-origin")),
                recipient: endpoint("local", None),
                conversation: "fixture-conversation".into(),
                mission: None,
                task: None,
            },
            expires_at_ms: 100,
            allowed: Capabilities { publish: true, receive: true, report_consumption: true },
        }
    }

    fn grant(route: &Route) -> Grant<'_> {
        Grant { route, can_send: true, can_receive: true, allowed_artifacts: &[] }
    }

    async fn wire(raw: &[u8]) -> Vec<u8> {
        let mut line = raw.to_vec();
        line.push(b'\n');
        let mut input = BufReader::with_capacity(7, line.as_slice());
        let decoded = read_raw_peer_frame(&mut input).await.unwrap();
        assert_eq!(decoded, raw);
        decoded
    }

    #[tokio::test]
    async fn async_peer_raw_reader_retains_original_cr_whitespace_unicode_and_next_frame() {
        let first = " \t{\"note\":\"Đã nhận 🦀\",\"literal\":\"\\n\"}\r";
        let second = " \t{\"note\":\"기록\"}";
        let mut bytes = first.as_bytes().to_vec();
        bytes.push(b'\n');
        bytes.extend_from_slice(second.as_bytes());
        bytes.push(b'\n');
        let mut sync = bytes.as_slice();
        // Deliberately allow the buffered reader to prefetch both lines.
        // Consuming the first must preserve the exact second line.
        let mut input = BufReader::new(bytes.as_slice());
        for expected in [first.as_bytes(), second.as_bytes()] {
            let ordinary = read_peer_frame(&mut sync).unwrap();
            let actual = read_raw_peer_frame(&mut input).await.unwrap();
            assert_eq!(ordinary, expected);
            assert_eq!(actual, expected);
        }
        assert!(read_raw_peer_frame(&mut input).await.is_err());
        // A newline-only record has zero payload bytes; the reader preserves
        // it as the synchronous contract does, and the typed decoder rejects.
        let empty = wire(b"").await;
        assert!(matches!(PeerBridge::open(&access(), &empty, 1), Err(ProviderError::Invalid)));
    }

    #[tokio::test]
    async fn async_peer_raw_limit_counts_lf_and_rejects_oversized_padding_and_partial_line() {
        let a = access();
        let mut exact = vec![b' '; MAX_FRAME as usize - 1 - HELLO.len()];
        exact.extend_from_slice(HELLO);
        exact.push(b'\n');
        assert_eq!(exact.len(), MAX_FRAME as usize);
        let mut sync = exact.as_slice();
        let expected = read_peer_frame(&mut sync).unwrap();
        let mut reader = BufReader::new(exact.as_slice());
        let frame = read_raw_peer_frame(&mut reader).await.unwrap();
        assert_eq!(frame, expected);
        assert_eq!(frame.len(), MAX_FRAME as usize - 1);
        assert!(PeerBridge::open(&a, &frame, 1).is_ok());

        // The old Value normalization could shrink this raw oversize
        // message to the same valid hello. It is not an admitted wire line.
        let mut oversized = vec![b' '];
        oversized.extend_from_slice(&exact);
        assert_eq!(oversized.len(), MAX_FRAME as usize + 1);
        assert!(read_peer_frame(&mut oversized.as_slice()).is_err());
        let mut reader = BufReader::new(oversized.as_slice());
        assert!(read_raw_peer_frame(&mut reader).await.is_err());

        for partial in [HELLO, &exact[..exact.len() - 1], &oversized[..oversized.len() - 1]] {
            let mut sync = partial;
            assert!(read_peer_frame(&mut sync).is_err());
            let mut reader = BufReader::new(partial);
            assert!(read_raw_peer_frame(&mut reader).await.is_err());
        }
    }

    #[tokio::test]
    async fn raw_hello_duplicate_decoded_fields_and_invalid_utf8_reach_typed_rejection() {
        let a = access();
        for invalid in [
            br#"{"protocol":"reject","protocol":"dreaming-peer/1","capabilities":{"publish":true,"receive":true,"report_consumption":true}}"#.as_slice(),
            br#"{"protoc\u006fl":"reject","protocol":"dreaming-peer/1","capabilities":{"publish":true,"receive":true,"report_consumption":true}}"#.as_slice(),
            br#"{"protocol":"dreaming-peer/1","capabilities":{"publish":false,"publish":true,"receive":true,"report_consumption":true}}"#.as_slice(),
        ] {
            let frame = wire(invalid).await;
            assert!(matches!(PeerBridge::open(&a, &frame, 1), Err(ProviderError::Invalid)));
        }
        let wrong_utf8 = b"{\"protocol\":\"\xff\",\"capabilities\":{}}";
        let frame = wire(wrong_utf8).await;
        assert!(matches!(PeerBridge::open(&a, &frame, 1), Err(ProviderError::Invalid)));
        let valid = wire(HELLO).await;
        assert!(PeerBridge::open(&a, &valid, 1).is_ok());
    }

    #[tokio::test]
    async fn raw_duplicate_receipt_and_reply_members_do_not_mutate_claim_or_mailbox() {
        let a = access();
        let hello = wire(HELLO).await;
        let (bridge, _) = PeerBridge::open(&a, &hello, 1).unwrap();
        let reverse = Route {
            sender: a.inbound.recipient.clone(),
            recipient: a.inbound.sender.clone(),
            ..a.inbound.clone()
        };
        let outbound = grant(&reverse);
        let inbound = grant(&a.inbound);
        let mut mailbox = Mailbox::default();
        let seq = mailbox.enqueue(&outbound, Message {
            message_id: "question".into(), idempotency_key: "question-key".into(),
            correlation_id: "question".into(), reply_to: None, causation_id: None,
            created_at_ms: 2, payload: Payload::Question("Ready?".into()),
        }, 2).unwrap().seq;
        let delivery = mailbox.claim(&outbound, seq, Activity::Idle).unwrap().unwrap();
        // Observe the admitted wire attempt instead of accessing the private
        // mailbox claim epoch from this sibling module.
        let offered = bridge.offer(&a, &outbound, &mailbox, &delivery, 3).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&offered).unwrap(),
            json!({"message": &delivery.message, "attempt": 1})
        );
        let before = serde_json::to_value(&mailbox).unwrap();
        for invalid in [
            br#"{"message_id":"wrong","message_id":"question","attempt":1,"stage":"delivered"}"#.as_slice(),
            br#"{"message_id":"question","attempt":2,"attempt":1,"stage":"delivered"}"#.as_slice(),
            br#"{"message_id":"question","attempt":1,"stage":"cancelled","stage":"delivered"}"#.as_slice(),
        ] {
            let frame = wire(invalid).await;
            assert_eq!(
                bridge.observe(&a, &outbound, &mut mailbox, &delivery, &frame, 4),
                Err(ProviderError::Invalid)
            );
            assert_eq!(serde_json::to_value(&mailbox).unwrap(), before);
            assert_eq!(mailbox.receipt(&reverse, seq).unwrap().stage, Stage::Sending);
        }
        let delivered = wire(br#"{"message_id":"question","attempt":1,"stage":"delivered"}"#).await;
        assert_eq!(
            bridge.observe(&a, &outbound, &mut mailbox, &delivery, &delivered, 4).unwrap().stage,
            Stage::Delivered
        );
        let consumed = wire(br#"{"message_id":"question","attempt":1,"stage":"consumed"}"#).await;
        assert_eq!(
            bridge.observe(&a, &outbound, &mut mailbox, &delivery, &consumed, 5).unwrap().stage,
            Stage::Consumed
        );
        let before = serde_json::to_value(&mailbox).unwrap();
        let duplicate = br#"{"message":{"message_id":"wrong","message_id":"reply","idempotency_key":"reply-key","correlation_id":"question","reply_to":"question","causation_id":"question","created_at_ms":6,"payload":{"reply":"ready"}}}"#;
        let duplicate_nested = br#"{"message":{"message_id":"reply","idempotency_key":"reply-key","correlation_id":"wrong","correlation_id":"question","reply_to":"question","causation_id":"question","created_at_ms":6,"payload":{"reply":"ready"}}}"#;
        for invalid in [duplicate.as_slice(), duplicate_nested.as_slice()] {
            let frame = wire(invalid).await;
            assert!(matches!(
                bridge.submit(&a, &inbound, &mut mailbox, &frame, 6),
                Err(ProviderError::Invalid)
            ));
            assert_eq!(serde_json::to_value(&mailbox).unwrap(), before);
            assert_eq!(mailbox.receipt(&reverse, seq).unwrap().stage, Stage::Consumed);
        }
        let valid = serde_json::to_vec(&json!({"message":{
            "message_id":"reply","idempotency_key":"reply-key","correlation_id":"question",
            "reply_to":"question","causation_id":"question","created_at_ms":6,
            "payload":{"reply":"Đã nhận 🦀"}
        }})).unwrap();
        let frame = wire(&valid).await;
        let (receipt, ack) = bridge.submit(&a, &inbound, &mut mailbox, &frame, 6).unwrap();
        assert_eq!(receipt.stage, Stage::Persisted);
        assert_eq!(mailbox.receipt(&reverse, seq).unwrap().stage, Stage::Replied);
        assert_eq!(serde_json::from_slice::<Value>(&ack).unwrap(),
            json!({"message_id":"reply","stage":"persisted"}));
    }
}
