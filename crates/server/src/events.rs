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
    chat_first: bool,
    until: Instant,
    _slot: OwnedSemaphorePermit,
}

impl Follow {
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Self)> {
        let chat = if self.initial {
            false
        } else {
            // A single bounded feed. Initially prefer the revision; after
            // each regular emission prefer the other source on the next
            // tie. Either ready source can still proceed on its own.
            // Retain the original order for an already closed chat watch.
            let chat_first = self.chat_first && self.chats.has_changed().is_ok();
            timeout_at(self.until, async {
                if chat_first {
                    tokio::select! {
                        biased;
                        result = self.chats.changed() => result.map(|_| true),
                        result = self.revisions.changed() => result.map(|_| false),
                    }
                } else {
                    tokio::select! {
                        biased;
                        result = self.revisions.changed() => result.map(|_| false),
                        result = self.chats.changed() => result.map(|_| true),
                    }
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
        // Connecting is not a regular emission for fairness: the first
        // simultaneous invalidations still prefer the workspace revision.
        if !self.initial {
            self.chat_first = !chat;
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
        chat_first: false,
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
            chat_first: false,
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
            chat_first: false,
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

    #[tokio::test]
    async fn simultaneous_invalidations_alternate_even_while_both_refill() {
        let (tx, revisions) = watch::channel(0);
        let (changed, chats) = watch::channel(());
        let slots = Arc::new(Semaphore::new(1));
        let follow = Follow {
            revisions,
            chats,
            initial: true,
            chat_first: false,
            until: Instant::now() + Duration::from_secs(60),
            _slot: slots.clone().try_acquire_owned().unwrap(),
        };

        // Initial latest revision, not a chat invalidation or preference flip.
        tx.send_replace(1);
        tx.send_replace(2);
        changed.send_replace(());
        let (_, mut follow) = follow.next().await.unwrap();
        assert_eq!(*follow.revisions.borrow(), 2);
        assert!(!follow.revisions.has_changed().unwrap());
        assert!(follow.chats.has_changed().unwrap());

        for cycle in 0..32u64 {
            let latest = 4 + cycle * 3;
            tx.send_replace(latest - 1);
            tx.send_replace(latest);
            changed.send_replace(());
            changed.send_replace(());
            assert!(follow.revisions.has_changed().unwrap() && follow.chats.has_changed().unwrap());

            // Both ready: revision first on connect and after every chat.
            let (_, after_revision) = follow.next().await.unwrap();
            assert_eq!(*after_revision.revisions.borrow(), latest);
            assert!(!after_revision.revisions.has_changed().unwrap());
            assert!(after_revision.chats.has_changed().unwrap());

            // Refill revision before polling again. Chat must still proceed;
            // it must leave that newer revision unseen for the next poll.
            tx.send_replace(latest + 1);
            assert!(after_revision.revisions.has_changed().unwrap()
                && after_revision.chats.has_changed().unwrap());
            let (_, after_chat) = after_revision.next().await.unwrap();
            assert!(!after_chat.chats.has_changed().unwrap());
            assert!(after_chat.revisions.has_changed().unwrap());
            assert_eq!(*after_chat.revisions.borrow(), latest + 1);
            assert_eq!(slots.available_permits(), 0);
            follow = after_chat;
        }

        // Drain exactly the latest buffered revision, then prove that a
        // nonpreferred lone revision and a nonpreferred lone chat each
        // proceed in the next call without another producer event.
        let (_, follow) = follow.next().await.unwrap();
        assert!(!follow.revisions.has_changed().unwrap());
        assert!(!follow.chats.has_changed().unwrap());
        tx.send_replace(500);
        let (_, follow) = follow.next().await.unwrap();
        assert_eq!(*follow.revisions.borrow(),500);
        assert!(!follow.revisions.has_changed().unwrap());
        changed.send_replace(());
        let (_, follow) = follow.next().await.unwrap();
        assert!(!follow.chats.has_changed().unwrap());
        changed.send_replace(());
        let (_, follow) = follow.next().await.unwrap();
        assert!(!follow.chats.has_changed().unwrap());
        assert!(!follow.revisions.has_changed().unwrap());
        drop(follow);
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn chat_priority_does_not_emit_after_expiry_or_revision_close() {
        for expire in [true, false] {
            let (tx, revisions) = watch::channel(0);
            let (changed, chats) = watch::channel(());
            let slots = Arc::new(Semaphore::new(1));
            let follow = Follow {
                revisions,
                chats,
                initial: false,
                chat_first: false,
                until: Instant::now() + Duration::from_secs(60),
                _slot: slots.clone().try_acquire_owned().unwrap(),
            };
            tx.send_replace(1);
            let (_, mut follow) = follow.next().await.unwrap();
            assert!(follow.chat_first);
            tx.send_replace(2);
            changed.send_replace(());
            if expire {
                follow.until = Instant::now();
            } else {
                drop(tx);
            }
            assert!(follow.next().await.is_none());
            assert_eq!(slots.available_permits(),1);
        }
    }

    #[tokio::test]
    async fn already_closed_chat_preserves_revision_first_then_releases_slot() {
        for final_buffered_chat in [false, true] {
            let (tx, revisions) = watch::channel(0);
            let (changed, chats) = watch::channel(());
            let slots = Arc::new(Semaphore::new(1));
            let follow = Follow {
                revisions,
                chats,
                initial: false,
                chat_first: false,
                until: Instant::now() + Duration::from_secs(60),
                _slot: slots.clone().try_acquire_owned().unwrap(),
            };
            tx.send_replace(1);
            let (_, follow) = follow.next().await.unwrap();
            assert!(follow.chat_first);
            if final_buffered_chat {
                changed.send_replace(());
            }
            drop(changed);
            tx.send_replace(2);
            let (_, follow) = follow.next().await.unwrap();
            assert_eq!(*follow.revisions.borrow(), 2);
            assert!(!follow.revisions.has_changed().unwrap());
            let follow = if final_buffered_chat {
                // has_changed() reports a closed watch, but changed() still
                // returns its final unseen value. The fallback order does
                // not suppress it when no new revision is pending.
                let (_, follow) = follow.next().await.unwrap();
                assert!(!follow.chat_first);
                assert!(!follow.revisions.has_changed().unwrap());
                follow
            } else {
                follow
            };
            assert!(follow.next().await.is_none());
            assert_eq!(slots.available_permits(), 1);
        }
    }
}
