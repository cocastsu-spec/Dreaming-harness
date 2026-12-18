//! Offline policy leaf. This library neither grants real permissions nor dispatches operations.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

/// Operational scope, established by the caller from trusted context, never accepted directly
/// from a connector. Tab and project are intentionally not interchangeable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope<'a> {
    pub project: &'a str,
    pub tab: &'a str,
    pub generation: u64,
}

/// Only grants exact server/tool identities. No prefixes, glob expansion, or URI normalization.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ToolId<'a> {
    pub server: &'a str,
    pub tool: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exposure {
    DirectAndIndirect,
    IndirectOnly,
    Hidden,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permission {
    Granted,
    Denied,
    Revoked,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reach {
    Direct,
    Indirect,
    Nested,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Eligible,
    InvalidIdentity,
    ScopeMismatch,
    CatalogChanged,
    Unknown,
    Denied,
    Revoked,
    NotExposed,
}

#[derive(Clone, Copy)]
struct Rule {
    exposure: Exposure,
    permission: Permission,
}

/// The issuer owns this structure and is responsible for reading it immediately before any
/// operational effect. The returned decision is not a token and must never be cached as one.
pub struct Catalog<'a> {
    scope: Scope<'a>,
    revision: u64,
    rules: BTreeMap<ToolId<'a>, Rule>,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && value != "."
        && value != ".."
}

fn valid_scope(scope: &Scope<'_>) -> bool {
    scope.generation != 0 && valid_id(scope.project) && valid_id(scope.tab)
}

impl<'a> Catalog<'a> {
    pub fn new(scope: Scope<'a>) -> Option<Self> {
        valid_scope(&scope).then(|| Self {
            scope,
            revision: 1,
            rules: BTreeMap::new(),
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Trusted local policy update. Replaces exposure and authority atomically in the leaf.
    /// Every accepted update invalidates prior observations, even if the values are unchanged.
    pub fn set(
        &mut self,
        id: ToolId<'a>,
        exposure: Exposure,
        permission: Permission,
    ) -> bool {
        if !valid_id(id.server) || !valid_id(id.tool) {
            return false;
        }
        let Some(next) = self.revision.checked_add(1) else {
            // Exhaustion must not preserve a usable approval over a failed update.
            self.rules.clear();
            return false;
        };
        self.rules.insert(
            id,
            Rule {
                exposure,
                permission,
            },
        );
        self.revision = next;
        true
    }

    pub fn check(
        &self,
        scope: &Scope<'_>,
        observed_revision: u64,
        id: ToolId<'_>,
        reach: Reach,
    ) -> Decision {
        if !valid_scope(scope) || !valid_id(id.server) || !valid_id(id.tool) {
            return Decision::InvalidIdentity;
        }
        if scope != &self.scope {
            return Decision::ScopeMismatch;
        }
        if observed_revision != self.revision {
            return Decision::CatalogChanged;
        }
        let Some(rule) = self.rules.get(&id) else {
            return Decision::Unknown;
        };
        match rule.permission {
            Permission::Denied => return Decision::Denied,
            Permission::Revoked => return Decision::Revoked,
            Permission::Unknown => return Decision::Unknown,
            Permission::Granted => {}
        }
        match (rule.exposure, reach) {
            (Exposure::Hidden, _) | (Exposure::IndirectOnly, Reach::Direct) => Decision::NotExposed,
            (Exposure::DirectAndIndirect, _) | (Exposure::IndirectOnly, _) => Decision::Eligible,
        }
    }
}
