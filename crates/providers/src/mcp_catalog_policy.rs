//! Detached, inert owner-local MCP configuration/catalog display policy.
//!
//! This is a data-only Stage A, not an MCP client, parser, wire negotiation,
//! transport owner, credential store, auth, tool registry or execution gate.
//! A native host must independently qualify the actual owner, physical root,
//! config and authenticated peer before supplying these opaque identities.
//! No provider/agent/remote exposure or invocation exists through this API.
//! MCP reference: specification/2026-07-28/server/tools and server/utilities/
//! caching. The conservative local limits below are not protocol-wide limits.
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeSet, num::NonZeroU64, sync::Arc};

pub const MAX_PAGES: usize = 8;
pub const MAX_TOOLS: usize = 256;
pub const MAX_TOOL_NAME_BYTES: usize = 128;
pub const MAX_CURSOR_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reject {
    InvalidIdentity,
    InvalidMetadata,
    WrongOwner,
    WrongPeer,
    Hidden,
    Stale,
    Cursor,
    Duplicate,
    Limit,
    Exhausted,
}
type Result<T> = std::result::Result<T, Reject>;

/// Opaque nonzero fingerprint. Not a secret, credential or proof of a
/// preimage. No serde/Debug or raw bytes access through this type.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Fingerprint([u8; 32]);
impl Fingerprint {
    pub fn new(value: [u8; 32]) -> Result<Self> {
        if value == [0; 32] { return Err(Reject::InvalidIdentity); }
        Ok(Self(value))
    }
}

/// Exact native-owner data witness. A change in owner, physical root or
/// epoch requires a distinct policy instance; no implicit rebind.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct OwnerBinding {
    owner: Fingerprint,
    physical: Fingerprint,
    epoch: NonZeroU64,
}
impl OwnerBinding {
    pub fn new(owner: Fingerprint, physical: Fingerprint, epoch: u64) -> Result<Self> {
        Ok(Self { owner, physical, epoch: NonZeroU64::new(epoch).ok_or(Reject::InvalidIdentity)? })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum TransportKind {
    Stdio,
    StreamableHttp,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ProtocolVersion {
    Mcp2026_07_28,
}

/// Metadata only. A Scoped variant attests to NOTHING by itself. An actual
/// native auth owner separately checks expiry, ownership and scoped binding.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum AuthBinding {
    Anonymous,
    Scoped { epoch: NonZeroU64, scope: Fingerprint },
}
impl AuthBinding {
    pub fn scoped(epoch: u64, scope: Fingerprint) -> Result<Self> {
        Ok(Self::Scoped { epoch: NonZeroU64::new(epoch).ok_or(Reject::InvalidIdentity)?, scope })
    }
}

/// One exact server/config identity; deliberately no URL, path, argv,
/// environment, token, provider config, schema document or connection action.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Configuration {
    server: Fingerprint,
    config: Fingerprint,
    transport: TransportKind,
    protocol: ProtocolVersion,
    auth: AuthBinding,
}
impl Configuration {
    pub fn new(server: Fingerprint, config: Fingerprint, transport: TransportKind,
        protocol: ProtocolVersion, auth: AuthBinding) -> Self
    {
        Self { server, config, transport, protocol, auth }
    }
}

/// Raw MCP name, never case-folded, aliased, trimmed or normalized. This
/// accepts only a conservative ASCII name subset (not all legal upstream
/// strings). Digests are inert metadata, not schema validation or approval.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolDescriptor {
    name: String,
    input_schema: Fingerprint,
    output_schema: Option<Fingerprint>,
    descriptor: Option<Fingerprint>,
}
impl ToolDescriptor {
    pub fn new(name: &str, input_schema: Fingerprint, output_schema: Option<Fingerprint>,
        descriptor: Option<Fingerprint>) -> Result<Self>
    {
        if name.is_empty() || name.len() > MAX_TOOL_NAME_BYTES
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(Reject::InvalidMetadata);
        }
        Ok(Self { name:name.into(), input_schema, output_schema, descriptor })
    }
    pub fn raw_name(&self) -> &str { &self.name }
    pub fn input_schema_fingerprint(&self) -> Fingerprint { self.input_schema }
    pub fn output_schema_fingerprint(&self) -> Option<Fingerprint> { self.output_schema }
    pub fn descriptor_fingerprint(&self) -> Option<Fingerprint> { self.descriptor }
}

/// Cursor identity only. Raw opaque cursor bytes never retained or returned.
/// A future qualified transport must hold and supply the actual cursor
/// separately and bind its exact bytes to this tag before using it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CursorTag([u8; 32]);
impl CursorTag {
    pub fn from_bytes(value: &[u8]) -> Result<Self> {
        if value.is_empty() || value.len() > MAX_CURSOR_BYTES {
            return Err(Reject::InvalidMetadata);
        }
        let mut digest = Sha256::new();
        digest.update(b"dreaming-mcp-catalog-cursor-v1\0");
        digest.update(value);
        Ok(Self(digest.finalize().into()))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Binding {
    owner: OwnerBinding,
    configuration: Configuration,
    config_generation: u64,
    discovery_generation: u64,
    peer: Fingerprint,
}

/// Exact, move-only display-discovery attempt. One page consumes it and only
/// a validated continuation can yield its successor. No launch/call method.
pub struct DiscoveryAttempt {
    instance: Arc<()>,
    binding: Binding,
    expected: Option<CursorTag>,
    advertised: Vec<CursorTag>,
    tools: Vec<ToolDescriptor>,
    pages: usize,
}
impl DiscoveryAttempt {
    fn append(&mut self, requested: Option<CursorTag>, next: Option<CursorTag>,
        rows: &[ToolDescriptor]) -> Result<()>
    {
        if self.expected != requested { return Err(Reject::Cursor); }
        let count = self.tools.len().checked_add(rows.len()).ok_or(Reject::Limit)?;
        let pages = self.pages.checked_add(1).ok_or(Reject::Limit)?;
        if count > MAX_TOOLS || pages > MAX_PAGES || (pages == MAX_PAGES && next.is_some()) {
            return Err(Reject::Limit);
        }
        if next.is_some_and(|tag| self.advertised.contains(&tag)) {
            return Err(Reject::Cursor);
        }
        // All descriptors have bounded private construction. No copying of
        // the new page until the complete page has good count/cursor/names.
        {
            let mut names: BTreeSet<&str> = self.tools.iter().map(ToolDescriptor::raw_name).collect();
            for row in rows {
                if !names.insert(row.raw_name()) { return Err(Reject::Duplicate); }
            }
        }
        self.pages = pages;
        self.tools.extend_from_slice(rows);
        self.expected = next;
        if let Some(tag) = next { self.advertised.push(tag); }
        Ok(())
    }
}

pub enum PageProgress {
    More(DiscoveryAttempt),
    Complete,
}

struct Catalog {
    binding: Binding,
    generation: u64,
    tools: Vec<ToolDescriptor>,
}
enum State {
    Idle,
    Pending(Binding),
    Failed,
    Ready(Catalog),
}

pub enum Display<'a> {
    Hidden,
    NotRequested,
    Loading,
    Failed,
    Ready { generation: u64, tools: &'a [ToolDescriptor] },
}

/// A descriptive witness for one current display row, not a permit. Kept
/// nonclonable, nonserializable and opaque; no registry or execution path.
pub struct ToolDisplayWitness {
    instance: Arc<()>,
    binding: Binding,
    generation: u64,
    tool: ToolDescriptor,
}

pub struct CatalogPolicy {
    instance: Arc<()>,
    owner: OwnerBinding,
    configuration: Option<Configuration>,
    display: bool,
    exhausted: bool,
    config_generation: u64,
    discovery_generation: u64,
    catalog_generation: u64,
    state: State,
}
impl CatalogPolicy {
    pub fn new(owner: OwnerBinding) -> Self {
        Self { instance: Arc::new(()), owner, configuration: None, display: false,
            exhausted: false, config_generation: 0, discovery_generation: 0,
            catalog_generation: 0, state: State::Idle }
    }

    fn check_owner(&self, owner: &OwnerBinding) -> Result<()> {
        if &self.owner != owner { return Err(Reject::WrongOwner); }
        Ok(())
    }
    fn check_live(&self) -> Result<()> {
        if self.exhausted { return Err(Reject::Exhausted); }
        Ok(())
    }
    fn retire_exhausted(&mut self) -> Reject {
        self.exhausted = true;
        self.configuration = None;
        self.display = false;
        self.state = State::Idle;
        Reject::Exhausted
    }
    fn advance_config(&mut self) -> Result<()> {
        self.check_live()?;
        let Some(generation) = self.config_generation.checked_add(1) else {
            return Err(self.retire_exhausted());
        };
        self.config_generation = generation;
        self.state = State::Idle;
        Ok(())
    }

    /// Even byte-identical replacement invalidates every prior witness.
    /// Display remains disabled until an explicit display-only gesture.
    pub fn replace_configuration(&mut self, owner: &OwnerBinding,
        configuration: Configuration) -> Result<()>
    {
        self.check_owner(owner)?;
        self.advance_config()?;
        self.configuration = Some(configuration);
        self.display = false;
        Ok(())
    }

    /// Display toggle ONLY; never open, authenticate, discover via transport,
    /// authorize invocation, grant agents access or modify provider configs.
    pub fn set_display_enabled(&mut self, owner: &OwnerBinding, enabled: bool) -> Result<()> {
        self.check_owner(owner)?;
        self.check_live()?;
        if enabled && self.configuration.is_none() { return Err(Reject::Hidden); }
        if self.display != enabled {
            self.advance_config()?;
            self.display = enabled;
        }
        Ok(())
    }

    /// Explicit retire/revoke; discard config and all current/pending display
    /// metadata. No credential operations. Actual credentials are elsewhere.
    /// The native owner MUST invoke retirement on peer loss, auth expiry,
    /// owner revocation or config withdrawal before displaying again. This
    /// module has no clock, I/O or ability to observe those events itself.
    pub fn revoke_configuration(&mut self, owner: &OwnerBinding) -> Result<()> {
        self.check_owner(owner)?;
        self.advance_config()?;
        self.display = false;
        self.configuration = None;
        Ok(())
    }

    /// Start a new metadata collection generation; no external operation.
    /// Caller-supplied peer identity is only a qualified host data binding.
    /// Every refresh discards the previous catalog, even an empty one.
    pub fn begin_discovery(&mut self, owner: &OwnerBinding,
        peer: Fingerprint) -> Result<DiscoveryAttempt>
    {
        self.check_owner(owner)?;
        self.check_live()?;
        if !self.display { return Err(Reject::Hidden); }
        let configuration = self.configuration.ok_or(Reject::Hidden)?;
        let Some(generation) = self.discovery_generation.checked_add(1) else {
            return Err(self.retire_exhausted());
        };
        self.discovery_generation = generation;
        let binding = Binding { owner:*owner, configuration, config_generation:self.config_generation,
            discovery_generation:generation, peer };
        self.state = State::Pending(binding);
        Ok(DiscoveryAttempt { instance:Arc::clone(&self.instance), binding,
            expected:None, advertised:Vec::new(), tools:Vec::new(), pages:0 })
    }

    fn active(&self, owner: &OwnerBinding, attempt: &DiscoveryAttempt) -> Result<()> {
        self.check_owner(owner)?;
        self.check_live()?;
        if !self.display || !Arc::ptr_eq(&self.instance,&attempt.instance)
            || !matches!(&self.state, State::Pending(binding) if *binding == attempt.binding)
            || self.configuration != Some(attempt.binding.configuration)
            || self.owner != attempt.binding.owner
            || self.config_generation != attempt.binding.config_generation
            || self.discovery_generation != attempt.binding.discovery_generation
        {
            return Err(Reject::Stale);
        }
        Ok(())
    }

    /// A closed metadata page already decoded by a separately qualified
    /// host. An exact current attempt with any bad page/peer retires its
    /// whole generation. Foreign/stale attempts cannot poison a newer one.
    pub fn accept_page(&mut self, owner: &OwnerBinding, peer: Fingerprint,
        mut attempt: DiscoveryAttempt, requested: Option<CursorTag>,
        next: Option<CursorTag>, rows: &[ToolDescriptor]) -> Result<PageProgress>
    {
        self.active(owner,&attempt)?;
        if peer != attempt.binding.peer {
            self.state = State::Failed;
            return Err(Reject::WrongPeer);
        }
        if let Err(reason) = attempt.append(requested,next,rows) {
            self.state = State::Failed;
            return Err(reason);
        }
        if next.is_some() { return Ok(PageProgress::More(attempt)); }
        let Some(generation) = self.catalog_generation.checked_add(1) else {
            return Err(self.retire_exhausted());
        };
        self.catalog_generation = generation;
        self.state = State::Ready(Catalog { binding:attempt.binding, generation, tools:attempt.tools });
        Ok(PageProgress::Complete)
    }

    /// Explicit local metadata failure/abort. No external cancellation call.
    pub fn abort_discovery(&mut self, owner: &OwnerBinding, peer: Fingerprint,
        attempt: DiscoveryAttempt) -> Result<()>
    {
        self.active(owner,&attempt)?;
        self.state = State::Failed;
        if peer != attempt.binding.peer { return Err(Reject::WrongPeer); }
        Ok(())
    }

    pub fn display(&self, owner: &OwnerBinding) -> Result<Display<'_>> {
        self.check_owner(owner)?;
        if !self.display || self.exhausted { return Ok(Display::Hidden); }
        Ok(match &self.state {
            State::Idle => Display::NotRequested,
            State::Pending(_) => Display::Loading,
            State::Failed => Display::Failed,
            // Ready with zero rows is a complete terminal empty success.
            State::Ready(catalog) => Display::Ready { generation:catalog.generation, tools:&catalog.tools },
        })
    }
    pub fn witness_display_row(&self, owner: &OwnerBinding,
        exact_raw_name: &str) -> Result<Option<ToolDisplayWitness>>
    {
        self.check_owner(owner)?;
        if !self.display || self.exhausted { return Ok(None); }
        if exact_raw_name.len() > MAX_TOOL_NAME_BYTES { return Err(Reject::InvalidMetadata); }
        let State::Ready(catalog) = &self.state else { return Ok(None); };
        Ok(catalog.tools.iter().find(|tool| tool.raw_name() == exact_raw_name).map(|tool|
            ToolDisplayWitness { instance:Arc::clone(&self.instance), binding:catalog.binding,
                generation:catalog.generation, tool:tool.clone() }))
    }
    /// Display freshness only. This MUST NOT be used to admit any action or
    /// infer actual host readiness, tool availability, auth or permission.
    pub fn display_witness_is_current(&self, owner: &OwnerBinding,
        witness: &ToolDisplayWitness) -> bool
    {
        if self.check_owner(owner).is_err() || !self.display || self.exhausted
            || !Arc::ptr_eq(&self.instance,&witness.instance) { return false; }
        let State::Ready(catalog) = &self.state else { return false; };
        catalog.binding == witness.binding && catalog.generation == witness.generation
            && self.configuration == Some(witness.binding.configuration)
            && self.owner == witness.binding.owner
            && self.config_generation == witness.binding.config_generation
            && self.discovery_generation == witness.binding.discovery_generation
            && self.catalog_generation == witness.generation
            && catalog.tools.iter().any(|tool| tool == &witness.tool)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fp(value:u8) -> Fingerprint { Fingerprint::new([value;32]).unwrap() }
    fn owner() -> OwnerBinding { OwnerBinding::new(fp(1),fp(2),1).unwrap() }
    fn config() -> Configuration {
        Configuration::new(fp(3),fp(4),TransportKind::StreamableHttp,
            ProtocolVersion::Mcp2026_07_28,AuthBinding::Anonymous)
    }
    fn tool(name:&str) -> ToolDescriptor { ToolDescriptor::new(name,fp(5),None,None).unwrap() }
    fn cursor(index:u8) -> CursorTag { CursorTag::from_bytes(&[index]).unwrap() }
    fn policy() -> CatalogPolicy {
        let mut policy=CatalogPolicy::new(owner());
        policy.replace_configuration(&owner(),config()).unwrap();
        policy.set_display_enabled(&owner(),true).unwrap();
        policy
    }
    fn more(result:Result<PageProgress>) -> DiscoveryAttempt {
        match result.unwrap() { PageProgress::More(next)=>next, _=>panic!("expected continuation") }
    }
    fn load(policy:&mut CatalogPolicy, rows:&[ToolDescriptor]) {
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,None,None,rows),Ok(PageProgress::Complete)));
    }
    fn witness(policy:&CatalogPolicy,name:&str)->ToolDisplayWitness {
        policy.witness_display_row(&owner(),name).unwrap().unwrap()
    }

    #[test]
    fn bounded_exact_metadata_identity() {
        assert!(matches!(Fingerprint::new([0;32]),Err(Reject::InvalidIdentity)));
        assert!(matches!(OwnerBinding::new(fp(1),fp(2),0),Err(Reject::InvalidIdentity)));
        assert!(matches!(AuthBinding::scoped(0,fp(4)),Err(Reject::InvalidIdentity)));
        for name in [""," ","x y","x/y","x:y","x\nx","é","x\0x"] {
            assert!(matches!(ToolDescriptor::new(name,fp(5),None,None),Err(Reject::InvalidMetadata)));
        }
        assert!(ToolDescriptor::new(&"a".repeat(MAX_TOOL_NAME_BYTES),fp(5),None,None).is_ok());
        assert!(matches!(ToolDescriptor::new(&"a".repeat(MAX_TOOL_NAME_BYTES+1),fp(5),None,None),Err(Reject::InvalidMetadata)));
        assert!(matches!(CursorTag::from_bytes(&[]),Err(Reject::InvalidMetadata)));
        assert!(CursorTag::from_bytes(&[1;MAX_CURSOR_BYTES]).is_ok());
        assert!(matches!(CursorTag::from_bytes(&[1;MAX_CURSOR_BYTES+1]),Err(Reject::InvalidMetadata)));
        assert!(CursorTag::from_bytes(b"a").unwrap()!=CursorTag::from_bytes(b"a ").unwrap());
        let row=ToolDescriptor::new("x.A-b_0",fp(5),Some(fp(7)),Some(fp(8))).unwrap();
        assert_eq!(row.raw_name(),"x.A-b_0");
        assert!(row.input_schema_fingerprint()==fp(5));
        assert!(row.output_schema_fingerprint()==Some(fp(7)));
        assert!(row.descriptor_fingerprint()==Some(fp(8)));
    }

    #[test]
    fn configuration_is_hidden_default_and_display_is_separate() {
        let mut policy=CatalogPolicy::new(owner());
        assert!(matches!(policy.display(&owner()),Ok(Display::Hidden)));
        assert_eq!(policy.set_display_enabled(&owner(),true),Err(Reject::Hidden));
        assert!(matches!(policy.begin_discovery(&owner(),fp(6)),Err(Reject::Hidden)));
        policy.replace_configuration(&owner(),config()).unwrap();
        assert!(matches!(policy.display(&owner()),Ok(Display::Hidden)));
        assert!(matches!(policy.begin_discovery(&owner(),fp(6)),Err(Reject::Hidden)));
        policy.set_display_enabled(&owner(),true).unwrap();
        assert!(matches!(policy.display(&owner()),Ok(Display::NotRequested)));
        assert!(policy.witness_display_row(&owner(),"x").unwrap().is_none());
        assert!(matches!(policy.display(&OwnerBinding::new(fp(1),fp(7),1).unwrap()),Err(Reject::WrongOwner)));
    }

    #[test]
    fn terminal_empty_is_distinct_from_partial_failed_and_revoked() {
        let mut policy=policy();
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(policy.display(&owner()),Ok(Display::Loading)));
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,None,Some(cursor(1)),&[]));
        assert!(matches!(policy.display(&owner()),Ok(Display::Loading)));
        policy.abort_discovery(&owner(),fp(6),attempt).unwrap();
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
        load(&mut policy,&[]);
        assert!(matches!(policy.display(&owner()),Ok(Display::Ready { generation:1,tools }) if tools.is_empty()));
        policy.revoke_configuration(&owner()).unwrap();
        assert!(matches!(policy.display(&owner()),Ok(Display::Hidden)));
    }

    #[test]
    fn ordered_pages_exact_names_and_display_witness() {
        let mut policy=policy();
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,None,Some(cursor(1)),&[tool("X"),tool("x")]));
        assert!(policy.witness_display_row(&owner(),"X").unwrap().is_none());
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,Some(cursor(1)),None,&[tool("x.y"),tool("x-y"),tool("x_y")]),Ok(PageProgress::Complete)));
        let Display::Ready { generation,tools }=policy.display(&owner()).unwrap() else {panic!()};
        assert_eq!(generation,1);
        assert_eq!(tools.iter().map(ToolDescriptor::raw_name).collect::<Vec<_>>(),["X","x","x.y","x-y","x_y"]);
        let selected=witness(&policy,"X");
        assert!(policy.display_witness_is_current(&owner(),&selected));
        assert!(policy.witness_display_row(&owner()," X").unwrap().is_none());
    }

    #[test]
    fn duplicate_within_and_across_pages_retires_whole_generation() {
        let mut policy=policy();
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,None,None,&[tool("x"),tool("x")]),Err(Reject::Duplicate)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,None,Some(cursor(1)),&[tool("x")]));
        let other_schema=ToolDescriptor::new("x",fp(9),None,None).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,Some(cursor(1)),None,&[other_schema]),Err(Reject::Duplicate)));
        assert!(policy.witness_display_row(&owner(),"x").unwrap().is_none());
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
    }

    #[test]
    fn cursor_chain_missing_foreign_and_repeated_refused() {
        let mut policy=policy();
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,Some(cursor(1)),None,&[]),Err(Reject::Cursor)));
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,None,Some(cursor(1)),&[]));
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,None,None,&[]),Err(Reject::Cursor)));
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,None,Some(cursor(1)),&[]));
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,Some(cursor(2)),None,&[]),Err(Reject::Cursor)));
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,None,Some(cursor(1)),&[]));
        let attempt=more(policy.accept_page(&owner(),fp(6),attempt,Some(cursor(1)),Some(cursor(2)),&[]));
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,Some(cursor(2)),Some(cursor(1)),&[]),Err(Reject::Cursor)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
    }

    #[test]
    fn local_page_and_total_tool_caps_never_truncate() {
        let mut policy=policy();
        let mut a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let mut requested=None;
        for page in 1..MAX_PAGES {
            let next=Some(cursor(page as u8));
            a=more(policy.accept_page(&owner(),fp(6),a,requested,next,&[]));
            requested=next;
        }
        let rows:Vec<_>=(0..MAX_TOOLS).map(|i| tool(&format!("t{i}"))).collect();
        assert!(matches!(policy.accept_page(&owner(),fp(6),a,requested,None,&rows),Ok(PageProgress::Complete)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Ready{tools,..}) if tools.len()==MAX_TOOLS));
        let mut a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let mut requested=None;
        for page in 1..MAX_PAGES {
            let next=Some(cursor(page as u8));
            a=more(policy.accept_page(&owner(),fp(6),a,requested,next,&[]));
            requested=next;
        }
        assert!(matches!(policy.accept_page(&owner(),fp(6),a,requested,Some(cursor(8)),&[]),Err(Reject::Limit)));
        let a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let a=more(policy.accept_page(&owner(),fp(6),a,None,Some(cursor(1)),&rows));
        assert!(matches!(policy.accept_page(&owner(),fp(6),a,Some(cursor(1)),None,&[tool("extra")]),Err(Reject::Limit)));
        let a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let mut excessive=rows; excessive.push(tool("extra"));
        assert!(matches!(policy.accept_page(&owner(),fp(6),a,None,None,&excessive),Err(Reject::Limit)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
    }

    #[test]
    fn wrong_owner_physical_epoch_and_peer_are_not_authority() {
        let mut policy=policy();
        let wrong=[OwnerBinding::new(fp(9),fp(2),1).unwrap(),
            OwnerBinding::new(fp(1),fp(9),1).unwrap(),OwnerBinding::new(fp(1),fp(2),2).unwrap()];
        load(&mut policy,&[tool("x")]);
        let w=witness(&policy,"x");
        for foreign in wrong {
            assert!(matches!(policy.display(&foreign),Err(Reject::WrongOwner)));
            assert!(!policy.display_witness_is_current(&foreign,&w));
            assert_eq!(policy.revoke_configuration(&foreign),Err(Reject::WrongOwner));
            assert!(matches!(policy.begin_discovery(&foreign,fp(6)),Err(Reject::WrongOwner)));
        }
        assert!(policy.display_witness_is_current(&owner(),&w));
        let a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(policy.accept_page(&wrong[0],fp(6),a,None,None,&[]),Err(Reject::WrongOwner)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Loading)));
        let a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(7),a,None,None,&[]),Err(Reject::WrongPeer)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
        let a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert_eq!(policy.abort_discovery(&owner(),fp(7),a),Err(Reject::WrongPeer));
        assert!(matches!(policy.display(&owner()),Ok(Display::Failed)));
    }

    #[test]
    fn refresh_retires_old_attempt_and_old_display_even_equal_rows() {
        let mut policy=policy();
        load(&mut policy,&[tool("x")]);
        let w=witness(&policy,"x");
        let old=policy.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(!policy.display_witness_is_current(&owner(),&w));
        let new=policy.begin_discovery(&owner(),fp(7)).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(6),old,None,None,&[tool("x")]),Err(Reject::Stale)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Loading)));
        assert!(matches!(policy.accept_page(&owner(),fp(7),new,None,None,&[tool("x")]),Ok(PageProgress::Complete)));
        assert!(!policy.display_witness_is_current(&owner(),&w));
        assert!(policy.display_witness_is_current(&owner(),&witness(&policy,"x")));
    }

    #[test]
    fn config_transport_and_schema_aba_never_revives_old_identity() {
        let mut policy=policy();
        load(&mut policy,&[tool("x")]);
        let old=witness(&policy,"x");
        let attempt=policy.begin_discovery(&owner(),fp(6)).unwrap();
        policy.replace_configuration(&owner(),Configuration::new(fp(3),fp(7),TransportKind::Stdio,
            ProtocolVersion::Mcp2026_07_28,AuthBinding::Anonymous)).unwrap();
        policy.set_display_enabled(&owner(),true).unwrap();
        load(&mut policy,&[ToolDescriptor::new("x",fp(7),Some(fp(8)),None).unwrap()]);
        let middle=witness(&policy,"x");
        assert!(!policy.display_witness_is_current(&owner(),&old));
        policy.replace_configuration(&owner(),config()).unwrap();
        assert!(matches!(policy.display(&owner()),Ok(Display::Hidden)));
        policy.set_display_enabled(&owner(),true).unwrap();
        load(&mut policy,&[tool("x")]);
        assert!(!policy.display_witness_is_current(&owner(),&old));
        assert!(!policy.display_witness_is_current(&owner(),&middle));
        assert!(matches!(policy.accept_page(&owner(),fp(6),attempt,None,None,&[]),Err(Reject::Stale)));
        assert!(policy.display_witness_is_current(&owner(),&witness(&policy,"x")));
    }

    #[test]
    fn auth_change_disable_revoke_and_identical_replacement_all_retire() {
        let mut policy=policy();
        let scoped=Configuration::new(fp(3),fp(4),TransportKind::StreamableHttp,
            ProtocolVersion::Mcp2026_07_28,AuthBinding::scoped(1,fp(8)).unwrap());
        policy.replace_configuration(&owner(),scoped).unwrap();
        policy.set_display_enabled(&owner(),true).unwrap();
        load(&mut policy,&[tool("x")]); let first=witness(&policy,"x");
        let pending=policy.begin_discovery(&owner(),fp(6)).unwrap();
        let next=Configuration::new(fp(3),fp(4),TransportKind::StreamableHttp,
            ProtocolVersion::Mcp2026_07_28,AuthBinding::scoped(2,fp(9)).unwrap());
        policy.replace_configuration(&owner(),next).unwrap();
        policy.set_display_enabled(&owner(),true).unwrap();
        load(&mut policy,&[tool("x")]); let second=witness(&policy,"x");
        assert!(matches!(policy.accept_page(&owner(),fp(6),pending,None,None,&[]),Err(Reject::Stale)));
        assert!(!policy.display_witness_is_current(&owner(),&first));
        policy.set_display_enabled(&owner(),false).unwrap();
        assert!(!policy.display_witness_is_current(&owner(),&second));
        policy.set_display_enabled(&owner(),true).unwrap();
        load(&mut policy,&[tool("x")]); let third=witness(&policy,"x");
        policy.replace_configuration(&owner(),next).unwrap();
        assert!(!policy.display_witness_is_current(&owner(),&third));
        policy.set_display_enabled(&owner(),true).unwrap();
        let a=policy.begin_discovery(&owner(),fp(6)).unwrap();
        policy.revoke_configuration(&owner()).unwrap();
        assert!(matches!(policy.accept_page(&owner(),fp(6),a,None,None,&[]),Err(Reject::Stale)));
        assert!(matches!(policy.display(&owner()),Ok(Display::Hidden)));
        assert_eq!(policy.set_display_enabled(&owner(),true),Err(Reject::Hidden));
    }

    #[test]
    fn cross_instance_tokens_never_poison_or_match_equal_current_state() {
        let (mut a,mut b)=(policy(),policy());
        load(&mut a,&[tool("x")]); load(&mut b,&[tool("x")]);
        let wa=witness(&a,"x"); let wb=witness(&b,"x");
        assert!(!a.display_witness_is_current(&owner(),&wb));
        assert!(!b.display_witness_is_current(&owner(),&wa));
        let ta=a.begin_discovery(&owner(),fp(6)).unwrap();
        let tb=b.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(b.accept_page(&owner(),fp(6),ta,None,None,&[]),Err(Reject::Stale)));
        assert!(matches!(b.display(&owner()),Ok(Display::Loading)));
        assert!(matches!(b.accept_page(&owner(),fp(6),tb,None,None,&[]),Ok(PageProgress::Complete)));
    }

    #[test]
    fn all_generation_saturation_fails_closed_without_wrap() {
        let mut a=policy();
        a.config_generation=u64::MAX;
        load(&mut a,&[tool("x")]); let w=witness(&a,"x");
        assert_eq!(a.revoke_configuration(&owner()),Err(Reject::Exhausted));
        assert!(!a.display_witness_is_current(&owner(),&w));
        assert!(matches!(a.display(&owner()),Ok(Display::Hidden)));
        assert_eq!(a.replace_configuration(&owner(),config()),Err(Reject::Exhausted));
        let mut b=policy(); b.discovery_generation=u64::MAX-1;
        load(&mut b,&[tool("x")]); let w=witness(&b,"x");
        assert!(matches!(b.begin_discovery(&owner(),fp(6)),Err(Reject::Exhausted)));
        assert!(!b.display_witness_is_current(&owner(),&w));
        assert_eq!(b.discovery_generation,u64::MAX);
        let mut c=policy(); c.catalog_generation=u64::MAX-1;
        load(&mut c,&[tool("x")]); let w=witness(&c,"x");
        let t=c.begin_discovery(&owner(),fp(6)).unwrap();
        assert!(matches!(c.accept_page(&owner(),fp(6),t,None,None,&[]),Err(Reject::Exhausted)));
        assert!(!c.display_witness_is_current(&owner(),&w));
        assert_eq!(c.catalog_generation,u64::MAX);
        assert!(matches!(c.display(&owner()),Ok(Display::Hidden)));
    }
}
