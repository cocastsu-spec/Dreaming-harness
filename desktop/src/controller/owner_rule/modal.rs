//! Rust-owned per-UI-thread modal state. Neither LPARAM, window properties
//! nor control contents ever carry a pointer, token or owner reference.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
pub struct Slot<T>(RefCell<Option<Rc<T>>>);
impl<T> Slot<T> {
    pub const fn new() -> Self {
        Self(RefCell::new(None))
    }
    pub fn enter(&self, value: T) -> Option<Lease<'_, T>> {
        let mut s = self.0.try_borrow_mut().ok()?;
        if s.is_some() {
            return None;
        }
        let current = Rc::new(value);
        *s = Some(Rc::clone(&current));
        Some(Lease {
            owner: self,
            current,
        })
    }
    pub fn current(&self) -> Option<Rc<T>> {
        self.0.try_borrow().ok()?.clone()
    }
}
pub struct Lease<'a, T> {
    owner: &'a Slot<T>,
    pub current: Rc<T>,
}
impl<T> Drop for Lease<'_, T> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.owner.0.try_borrow_mut() {
            if s.as_ref().is_some_and(|v| Rc::ptr_eq(v, &self.current)) {
                s.take();
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    New,
    Opening,
    Ready,
    Closed,
}
pub struct WindowSeal {
    owner: usize,
    window: Cell<usize>,
    phase: Cell<Phase>,
}
impl WindowSeal {
    pub fn new(owner: usize) -> Self {
        Self {
            owner,
            window: Cell::new(0),
            phase: Cell::new(Phase::New),
        }
    }
    pub fn bind(&self, window: usize, owner: usize) -> bool {
        if self.phase.get() != Phase::New || window == 0 || self.owner == 0 || owner != self.owner {
            return false;
        }
        self.window.set(window);
        self.phase.set(Phase::Opening);
        true
    }
    pub fn ready(&self, window: usize, owner: usize) -> bool {
        if self.phase.get() != Phase::Opening || self.window.get() != window || owner != self.owner
        {
            return false;
        }
        self.phase.set(Phase::Ready);
        true
    }
    pub fn finish(&self, window: usize, owner: usize) -> bool {
        if self.phase.get() != Phase::Ready || self.window.get() != window || owner != self.owner {
            return false;
        }
        self.phase.set(Phase::Closed);
        true
    }
    pub fn destroy(&self, window: usize) {
        if window != 0 && self.window.get() == window {
            self.phase.set(Phase::Closed)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_open_and_duplicate_claims_do_not_change_custody() {
        let s = Slot::new();
        let first = s.enter(WindowSeal::new(10)).unwrap();
        assert!(s.enter(WindowSeal::new(20)).is_none());
        let callback = s.current().unwrap();
        assert!(!callback.bind(42, 20));
        assert!(callback.bind(42, 10));
        assert!(!callback.bind(43, 10));
        assert!(!callback.finish(42, 10));
        assert!(!callback.ready(43, 10));
        assert!(callback.ready(42, 10));
        assert!(!callback.finish(42, 20));
        assert!(callback.finish(42, 10));
        assert!(!callback.finish(42, 10));
        drop(first);
        assert!(s.current().is_none());
        let next = s.enter(WindowSeal::new(10)).unwrap();
        assert!(next.current.bind(42, 10)); // OS may reuse an HWND
        assert!(!callback.ready(42, 10));
        next.current.destroy(42);
        assert!(!next.current.ready(42, 10));
    }
}
