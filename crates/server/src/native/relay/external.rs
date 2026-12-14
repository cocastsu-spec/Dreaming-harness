//! A private inherited pipe is the link. The owner selects the one peer pinned
//! at host startup. The child can only answer this offer, never select a route.
use super::*;
use dreaming_providers::{
    bridge::{Capabilities, PeerAccess, PeerBridge},
    process::peer::Peer,
    Stage,
};
const FAILED: &str = "External handoff failed or its delivery is uncertain. No automatic replay.";

pub(super) fn begin(host: &Host, h: &mut History, i: usize) -> Result<(), Error> {
    let peer = host
        .native
        .peer
        .as_ref()
        .filter(|p| p.available())
        .ok_or(Error::Conflict)?
        .clone();
    let mut e = h.relay.exchanges[i].clone();
    if !e.authorized(h) {
        return Err(Error::Conflict);
    }
    let r = e.route.as_ref().ok_or(Error::Conflict)?;
    if r.recipient != *peer.endpoint() {
        return Err(Error::Conflict);
    }
    let channel = crate::key()?;
    let mut next = h.clone();
    let d = next
        .relay
        .mailbox
        .claim(&grant(r), e.seq.ok_or(Error::Conflict)?, Activity::Idle)
        .map_err(|_| Error::Conflict)?
        .ok_or(Error::Conflict)?;
    e.delivery = Some(d.clone());
    e.turn = Some(channel.clone());
    next.relay.exchanges[i] = e;
    persist(host, &next)?;
    *h = next;
    let host = host.clone();
    tokio::spawn(async move {
        if exchange(&host, &peer, &channel, &d).await.is_err() {
            if let Ok(mut h) = host.native.state.lock() {
                if let Some(i) = h
                    .relay
                    .exchanges
                    .iter()
                    .position(|e| e.turn.as_deref() == Some(&channel))
                {
                    let mut e = h.relay.exchanges[i].clone();
                    e.cancel(&mut h.relay.mailbox);
                    if let Some(t) = h.threads.iter_mut().find(|t| t.id == e.sender) {
                        t.message("system", FAILED.into());
                    }
                    h.relay.exchanges[i] = e;
                    let _ = persist(&host, &h);
                }
            }
        }
    });
    Ok(())
}

async fn exchange(host: &Host, peer: &Peer, channel: &str, d: &Delivery) -> Result<(), String> {
    let mut inbound = d.route.clone();
    std::mem::swap(&mut inbound.sender, &mut inbound.recipient);
    let access = PeerAccess {
        owner_id: host.native.project.clone(),
        channel_id: channel.into(),
        origin: inbound.sender.link_origin.clone().ok_or(FAILED)?,
        inbound,
        expires_at_ms: now() + 90_000,
        allowed: Capabilities {
            publish: true,
            receive: true,
            report_consumption: true,
        },
    };
    let mut bridge = None;
    let dir = host.native.scratch.join(format!("peer-{channel}"));
    std::fs::create_dir(&dir).map_err(|_| FAILED)?;
    let result = peer
        .exchange(&dir, |step, frame| {
            let mut h = host.native.state.lock().map_err(|_| FAILED)?;
            let i = h
                .relay
                .exchanges
                .iter()
                .position(|e| e.turn.as_deref() == Some(channel) && e.authorized(&h))
                .ok_or(FAILED)?;
            if !peer.available() {
                return Err(FAILED.into());
            }
            let mut next = h.clone();
            let mailbox = &mut next.relay.mailbox;
            let mut output = vec![];
            match step {
                0 => {
                    let (opened, hello) =
                        PeerBridge::open(&access, frame, now()).map_err(|_| FAILED)?;
                    let hello_data: Value = serde_json::from_slice(&hello).map_err(|_| FAILED)?;
                    if serde_json::to_value(access.allowed).map_err(|_| FAILED)?
                        != hello_data["capabilities"]
                    {
                        return Err(FAILED.into());
                    }
                    let offer = opened
                        .offer(&access, &grant(&d.route), mailbox, d, now())
                        .map_err(|_| FAILED)?;
                    output.extend([hello, offer]);
                    bridge = Some(opened);
                }
                1 | 2 => {
                    let r = bridge
                        .as_ref()
                        .ok_or(FAILED)?
                        .observe(&access, &grant(&d.route), mailbox, d, frame, now())
                        .map_err(|_| FAILED)?;
                    if r.stage
                        != if step == 1 {
                            Stage::Delivered
                        } else {
                            Stage::Consumed
                        }
                    {
                        return Err(FAILED.into());
                    }
                }
                3 => {
                    let (receipt, ack) = bridge
                        .as_ref()
                        .ok_or(FAILED)?
                        .submit(&access, &grant(&access.inbound), mailbox, frame, now())
                        .map_err(|_| FAILED)?;
                    let valid = mailbox.entries().any(|(r, m, s)| {
                        s.seq == receipt.seq
                            && r == &access.inbound
                            && m.reply_to.as_ref() == Some(&d.message.message_id)
                            && matches!(&m.payload,Payload::Reply(t) if safe(t)==*t)
                    });
                    if !valid {
                        return Err(FAILED.into());
                    }
                    let e = &mut next.relay.exchanges[i];
                    e.seq = Some(receipt.seq);
                    e.route = Some(access.inbound.clone());
                    e.turn = None;
                    e.delivery = None;
                    output.push(ack);
                }
                _ => return Err(FAILED.into()),
            }
            persist(host, &next).map_err(|_| FAILED)?;
            *h = next;
            if step == 3 {
                drain(host, &mut h)
            }
            Ok(output)
        })
        .await;
    let _ = std::fs::remove_dir(dir);
    result
}
