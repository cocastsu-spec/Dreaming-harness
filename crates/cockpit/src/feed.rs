//! A short-lived, single-owner feed. The host keeps the writer on its
//! blocking worker. A workspace read can only copy the last completed view.
use crate::{
    ActiveModel, CredentialSlot, Error, Pin, ReadGrant, Resource, Router, RouterView, RuntimeModel,
    Transport,
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Lease {
    last: Mutex<Option<SystemTime>>,
    until: SystemTime,
    deadline: Instant,
}
impl Lease {
    fn new(expires_at: u64) -> Result<Self, Error> {
        let start = Instant::now();
        let issued = SystemTime::now();
        let until = UNIX_EPOCH
            .checked_add(Duration::from_secs(expires_at))
            .ok_or(Error::InvalidConfiguration)?;
        let remaining = until
            .duration_since(issued)
            .map_err(|_| Error::Unauthorized)?;
        let deadline = start
            .checked_add(remaining)
            .ok_or(Error::InvalidConfiguration)?;
        Ok(Self {
            last: Mutex::new(Some(issued)),
            until,
            deadline,
        })
    }

    fn now(&self) -> Result<u64, Error> {
        self.check(|| (SystemTime::now(), Instant::now()))
    }

    fn check(&self, sample: impl FnOnce() -> (SystemTime, Instant)) -> Result<u64, Error> {
        // Sample under this short clock-only lock so a paused thread cannot
        // make a later sample look older. An observed rollback must never
        // turn a stale catalog into a fresh catalog, even before grant expiry.
        let mut last = self.last.lock().map_err(|_| Error::Unauthorized)?;
        let (wall, tick) = sample();
        if last.is_none_or(|previous| wall < previous)
            || wall >= self.until
            || tick >= self.deadline
        {
            *last = None;
            return Err(Error::Unauthorized);
        }
        *last = Some(wall);
        Ok(wall
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unauthorized)?
            .as_secs())
    }

    fn close(&self) {
        if let Ok(mut last) = self.last.lock() {
            *last = None;
        }
    }
}

struct Channel {
    lease: Lease,
    owner: String,
    project: String,
    ttl: u64,
    view: Mutex<Arc<RouterView>>,
}

/// Move into the authenticated host. Dropping either side revokes both.
/// No transport, secret store, credential slot or refresh method is accessible here.
pub struct RouterReader(Arc<Channel>);

impl RouterReader {
    pub fn view(&self, caller: &str, project: &str) -> Result<RouterView, Error> {
        if self.0.owner != caller || self.0.project != project {
            return Err(Error::Forbidden);
        }
        self.0.lease.now()?;
        let published = self.0.view.lock().map_err(|_| Error::Forbidden)?.clone();
        let mut view = (*published).clone();
        let lease = &self.0.lease;
        let now = lease.now()?;
        let remaining = lease
            .until
            .duration_since(SystemTime::now())
            .unwrap_or_default()
            .min(lease.deadline.saturating_duration_since(Instant::now()));
        view.age(now, self.0.ttl, remaining.as_millis().min(3_600_000) as u64);
        Ok(view)
    }
}

impl Drop for RouterReader {
    fn drop(&mut self) {
        self.0.lease.close();
    }
}

// Check before each optional call, not just at the start of a refresh.
// A request already in flight may finish, but cannot publish after expiry.
struct Scoped<T> {
    inner: T,
    channel: Arc<Channel>,
}
impl<T: Transport> Transport for Scoped<T> {
    fn get(&mut self, slot: CredentialSlot, resource: Resource) -> Result<(u16, Vec<u8>), Error> {
        self.channel.lease.now()?;
        self.inner.get(slot, resource)
    }
}

/// Owns one fresh router for a single trusted grant. Never reuse across
/// credential rotation: drop this writer, then install a newly bound pair.
pub struct RouterFeed<T> {
    router: Router<Scoped<T>>,
}

impl<T> Drop for RouterFeed<T> {
    fn drop(&mut self) {
        self.router.transport.channel.lease.close();
    }
}

impl<T: Transport> RouterFeed<T> {
    pub fn bind(
        grant: &ReadGrant<'_>,
        ttl_seconds: u64,
        transport: T,
    ) -> Result<(Self, RouterReader), Error> {
        if grant.owner_id.trim().is_empty() || grant.project_id.trim().is_empty() {
            return Err(Error::Forbidden);
        }
        let lease = Lease::new(grant.expires_at)?;
        lease.now()?;
        let channel = Arc::new(Channel {
            lease,
            owner: grant.owner_id.into(),
            project: grant.project_id.into(),
            ttl: ttl_seconds,
            view: Mutex::new(Arc::new(RouterView::unconfigured())),
        });
        let router = Router::new(
            grant.instance_id.into(),
            grant.slot,
            ttl_seconds,
            Scoped {
                inner: transport,
                channel: channel.clone(),
            },
        )?;
        let writer = Self { router };
        writer.publish(None)?;
        Ok((writer, RouterReader(channel)))
    }

    /// Require the approved deployment on the first read as well as subsequent ones.
    pub fn expect_service(&mut self, id: &str) -> Result<(), Error> {
        if id.trim().is_empty()
            || self.router.service_id.is_some()
            || self.router.last_attempt.is_some()
        {
            return Err(Error::InvalidConfiguration);
        }
        self.router.service_id = Some(id.into());
        Ok(())
    }

    /// A paired owner may request an early retry. Coalesce clicks for five seconds.
    pub fn retry(&mut self) -> Result<Option<u64>, Error> {
        let now = self.router.transport.channel.lease.now()?;
        if self
            .router
            .last_attempt
            .is_some_and(|at| now.saturating_sub(at) >= 5)
        {
            self.router.cache.refresh_at = None;
        }
        self.refresh(None)
    }

    /// Host-only, no scheduling. Call on a blocking worker; only completed
    /// observations are published. At most one upstream pass per refresh interval.
    pub fn refresh(&mut self, active: Option<ActiveModel<'_>>) -> Result<Option<u64>, Error> {
        let c = &self.router.transport.channel;
        let now = c.lease.now()?;
        if active.as_ref().is_some_and(|run| {
            !run.matches(
                &c.owner,
                &c.project,
                &self.router.cache.instance_id,
                self.router.slot,
            )
        }) {
            c.lease.close();
            return Err(Error::Forbidden);
        }
        let next = self.router.refresh(now).refresh_at;
        self.publish(active)?;
        Ok(next)
    }

    /// Pin a supported selection by value. Does not admit a run or dispatch.
    pub fn pin(
        &self,
        model: &str,
        effort: Option<&str>,
        capability: &RuntimeModel<'_>,
    ) -> Result<Pin, Error> {
        self.router.pin(
            self.router.transport.channel.lease.now()?,
            model,
            effort,
            capability,
        )
    }

    fn publish(&self, active: Option<ActiveModel<'_>>) -> Result<(), Error> {
        let c = &self.router.transport.channel;
        let now = c.lease.now()?;
        let grant = ReadGrant {
            owner_id: &c.owner,
            project_id: &c.project,
            instance_id: &self.router.cache.instance_id,
            slot: self.router.slot,
            expires_at: c
                .lease
                .until
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Unauthorized)?
                .as_secs(),
        };
        let result = RouterView::for_actor(&c.owner, &c.project, &grant, &self.router, active, now);
        let view = match result {
            Ok(view) => view,
            Err(err) => {
                c.lease.close();
                return Err(err);
            }
        };
        let mut last = c.view.lock().map_err(|_| Error::Forbidden)?;
        c.lease.now()?;
        *last = Arc::new(view);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiry_is_exclusive_sticky_and_bounded_by_both_clocks() {
        for case in ["wall", "monotonic", "rollback"] {
            let wall = UNIX_EPOCH + Duration::from_secs(1_000);
            let tick = Instant::now();
            let lease = Lease {
                last: Mutex::new(Some(wall)),
                until: wall + Duration::from_secs(60),
                deadline: tick + Duration::from_secs(60),
            };
            assert_eq!(lease.check(|| (wall, tick)), Ok(1_000));
            let expired = match case {
                "wall" => lease.check(|| (lease.until, tick)),
                "monotonic" => lease.check(|| (wall, lease.deadline)),
                _ => lease.check(|| (wall - Duration::from_secs(1), tick)),
            };
            assert_eq!(expired, Err(Error::Unauthorized));
            assert_eq!(lease.check(|| (wall, tick)), Err(Error::Unauthorized));
        }
    }

    #[test]
    fn an_observed_rollback_after_ttl_cannot_refill_a_model_lease() {
        let wall = UNIX_EPOCH + Duration::from_secs(1_000);
        let tick = Instant::now();
        let lease = Lease {
            last: Mutex::new(Some(wall)),
            until: wall + Duration::from_secs(120),
            deadline: tick + Duration::from_secs(120),
        };
        let sample =
            |w, t| lease.check(|| (wall + Duration::from_secs(w), tick + Duration::from_secs(t)));
        assert_eq!(sample(0, 0), Ok(1000));
        assert_eq!(sample(70, 70), Ok(1070));
        assert_eq!(sample(15, 71), Err(Error::Unauthorized));
        assert_eq!(sample(72, 72), Err(Error::Unauthorized));
    }
}
