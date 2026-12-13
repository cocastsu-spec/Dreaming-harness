//! Owner-only revision hints. An event is never a workspace or a grant.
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
    initial: bool,
    until: Instant,
    _slot: OwnedSemaphorePermit,
}

impl Follow {
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Self)> {
        if !self.initial {
            timeout_at(self.until, self.revisions.changed())
                .await
                .ok()?
                .ok()?;
        }
        // A stalled client can resume polling after the session has expired.
        // Recheck even when a value is already buffered in the watch channel.
        if Instant::now() >= self.until || self.revisions.has_changed().is_err() {
            return None;
        }
        self.initial = false;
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
        let slots = Arc::new(Semaphore::new(1));
        let follow = Follow {
            revisions,
            initial: false,
            until: Instant::now() - Duration::from_secs(1),
            _slot: slots.clone().try_acquire_owned().unwrap(),
        };
        tx.send_replace(1);
        assert!(follow.next().await.is_none());
        assert_eq!(slots.available_permits(), 1);
    }
}
