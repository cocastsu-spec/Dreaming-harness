//! Owner-only revision and chat invalidation hints. Never a readback or a grant.
use super::{problem, Host, SESSION_TTL};
use axum::{
    extract::State,
    http::{header, HeaderMap, Method, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use futures_util::stream;
use std::convert::Infallible;
use tokio::{
    sync::{watch, OwnedSemaphorePermit},
    time::{timeout_at, Instant},
};

/// Leave connections available for commands (in particular Stop) on HTTP/1.1.
pub(super) const MAX_STREAMS: usize = 4;

struct Follow {
    revisions: watch::Receiver<u64>,
    chats: watch::Receiver<()>,
    initial: bool,
    until: Instant,
    _slot: OwnedSemaphorePermit,
}

impl Follow {
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Self)> {
        let chat = if self.initial {
            false
        } else {
            // A single bounded feed. Do not let a token burst starve a
            // workspace revision, and never queue text or grants per tab.
            timeout_at(self.until, async {
                tokio::select! {
                    biased;
                    result = self.revisions.changed() => result.map(|_| false),
                    result = self.chats.changed() => result.map(|_| true),
                }
            })
            .await
            .ok()?
            .ok()?
        };
        // A stalled client can resume polling after the session has expired.
        // Recheck even when a value is already buffered in the watch channel.
        if Instant::now() >= self.until || self.revisions.has_changed().is_err() {
            return None;
        }
        self.initial = false;
        if chat {
            // Do not replace Last-Event-ID: it remains a workspace revision.
            return Some((Ok(Event::default().data("chat")), self));
        }
        let value = self.revisions.borrow_and_update().to_string();
        let event = Event::default().id(&value).data(&value);
        Some((Ok(event), self))
    }
}

pub(super) async fn events(
    State(host): State<Host>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET {
        return problem(StatusCode::METHOD_NOT_ALLOWED);
    }
    // The shared guard checks Host, request target, any Origin and the cookie.
    // Same-origin EventSource may omit Origin; require positive origin evidence
    // in that case. Don't accept a different local port as same-origin.
    let site = axum::http::HeaderName::from_static("sec-fetch-site");
    if (headers.contains_key(&site) || !headers.contains_key(header::ORIGIN))
        && super::unique(&headers, site) != Some("same-origin")
    {
        return problem(StatusCode::FORBIDDEN);
    }
    let until = match host.pairing.lock() {
        Ok(p) if p.authorized(&headers) => Instant::from_std(p.issued + SESSION_TTL),
        _ => return problem(StatusCode::UNAUTHORIZED),
    };
    let Ok(slot) = host.subscribers.try_acquire_owned() else {
        return problem(StatusCode::TOO_MANY_REQUESTS);
    };
    // Always send the latest committed revision on connect, including when
    // Last-Event-ID is present. No replay queue; slow tabs coalesce to latest.
    let follow = Follow {
        revisions: host.revisions,
        chats: host.native.changes(),
        initial: true,
        until,
        _slot: slot,
    };
    Sse::new(stream::unfold(follow, Follow::next))
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};
    use tokio::sync::Semaphore;

    #[tokio::test]
    async fn expired_feed_never_emits_even_a_buffered_revision() {
        let (tx, revisions) = watch::channel(0);
        let (changed, chats) = watch::channel(());
        let slots = Arc::new(Semaphore::new(1));
        let follow = Follow {
            revisions,
            chats,
            initial: false,
            until: Instant::now() - Duration::from_secs(1),
            _slot: slots.clone().try_acquire_owned().unwrap(),
        };
        tx.send_replace(1);
        changed.send_replace(());
        assert!(follow.next().await.is_none());
        assert_eq!(slots.available_permits(), 1);
    }
    #[tokio::test]
    async fn chat_bursts_coalesce_and_do_not_advance_or_starve_revisions() {
        let (tx, revisions) = watch::channel(41);
        let (changed, chats) = watch::channel(());
        let slots = Arc::new(Semaphore::new(1));
        let follow = Follow {
            revisions,
            chats,
            initial: true,
            until: Instant::now() + Duration::from_secs(2),
            _slot: slots.clone().try_acquire_owned().unwrap(),
        };
        let (_, follow) = follow.next().await.unwrap();
        for _ in 0..64 {
            changed.send_replace(());
        }
        tx.send_replace(42);
        let (_, follow) = follow.next().await.unwrap();
        assert!(!follow.revisions.has_changed().unwrap());
        assert!(follow.chats.has_changed().unwrap());
        let (_, follow) = follow.next().await.unwrap();
        assert!(!follow.chats.has_changed().unwrap());
        assert_eq!(*follow.revisions.borrow(), 42);
        assert_eq!(slots.available_permits(), 0);
        drop(follow);
        assert_eq!(slots.available_permits(), 1);
    }
}
