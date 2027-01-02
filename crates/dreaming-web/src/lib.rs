//! One Rust view and command adapter shared by the browser and desktop WebView.
use dreaming_ui_contract::{Command, MissionRow, ProfileRow, Workspace};
use serde_json::{json, Value};

#[cfg(target_arch = "wasm32")]
mod browser;
pub mod chat;
mod choices;
pub mod editor;
mod editor_view;
#[cfg(any(target_arch = "wasm32", test))]
mod export_view;
mod observation;
#[cfg(any(target_arch = "wasm32", test))]
mod palette_query;
mod preflight;
mod relay;
mod view;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    #[default]
    Tasks,
    Profiles,
    Supervisor,
    Router,
}

// Local Tasks inspector presentation only. Reported status is never a
// readiness predicate, command argument, actor selection, or state transition.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) enum TaskStatusChoice {
    #[default]
    All,
    ReportedStatus(String),
}

const TASK_STATUS_ORDER: [&str; 11] = [
    "stopped", "pending", "running", "waiting", "handback", "reviewing",
    "review_paused", "revision_required", "reviewed", "blocked", "accepted",
];

impl TaskStatusChoice {
    pub(crate) fn matches(&self, status: &str) -> bool {
        match self {
            Self::All => true,
            Self::ReportedStatus(value) => value.as_str() == status,
        }
    }

    pub(crate) fn count(&self, mission: &MissionRow) -> usize {
        mission.tasks.iter().filter(|task| self.matches(&task.status)).count()
    }

    pub(crate) fn value(&self) -> String {
        match self {
            Self::All => "all".into(),
            Self::ReportedStatus(value) => {
                // Attribute parsing may normalize CR/LF or replace NUL.
                // Encode the exact reported bytes for this local control only.
                let mut key = String::from("reported:");
                const HEX: &[u8; 16] = b"0123456789abcdef";
                for byte in value.bytes() {
                    key.push(char::from(HEX[(byte >> 4) as usize]));
                    key.push(char::from(HEX[(byte & 15) as usize]));
                }
                key
            }
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::All => "All statuses".into(),
            Self::ReportedStatus(value) if value.is_empty() => "Unspecified".into(),
            Self::ReportedStatus(value) if TASK_STATUS_ORDER.contains(&value.as_str()) => value.clone(),
            Self::ReportedStatus(value) => format!("Reported status: {}", value.escape_debug()),
        }
    }

    pub(crate) fn options(mission: &MissionRow, selected: &Self) -> Vec<Self> {
        let mut observed: std::collections::BTreeSet<String> =
            mission.tasks.iter().map(|task| task.status.clone()).collect();
        // An accepted readback may remove the selected status. Keep its
        // option (not any old rows) so a zero-match filter remains explicit.
        if let Self::ReportedStatus(value) = selected {
            observed.insert(value.clone());
        }
        let mut choices = vec![Self::All];
        for status in TASK_STATUS_ORDER {
            if observed.remove(status) {
                choices.push(Self::ReportedStatus(status.into()));
            }
        }
        choices.extend(observed.into_iter().map(Self::ReportedStatus));
        choices
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaskFilterScope {
    pub(crate) project: String,
    pub(crate) mission: String,
    pub(crate) generation: u64,
}

#[derive(Default)]
struct TaskStatusFilter {
    scope: Option<TaskFilterScope>,
    choice: TaskStatusChoice,
    // A local DOM lifetime token, never a project, Mission or command ID.
    epoch: u64,
}

// An optional lower scheduling allowance, not a provider grant or a token/
// billing cap. Finite local choices never let a new form increase parallelism.
macro_rules! mission_budget_choices {
    ($name:ident, $repr:ident, $default:ident; $($variant:ident = $number:literal => $label:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr($repr)]
        enum $name { $($variant = $number),+ }
        impl Default for $name {
            fn default() -> Self { Self::$default }
        }
        impl $name {
            const ALL: &'static [Self] = &[$(Self::$variant),+];
            fn number(self) -> $repr { self as $repr }
            fn value(self) -> String { self.number().to_string() }
            fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }
            fn parse(raw: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|choice| choice.value() == raw)
            }
        }
    };
}

mission_budget_choices!(BudgetTime, u32, TenMinutes;
    OneMinute = 60_000 => "1 minute",
    FiveMinutes = 300_000 => "5 minutes",
    TenMinutes = 600_000 => "10 minutes",
    ThirtyMinutes = 1_800_000 => "30 minutes",
    OneHour = 3_600_000 => "1 hour",
    TwoHours = 7_200_000 => "2 hours",
);
mission_budget_choices!(BudgetTurns, u32, Twelve;
    Three = 3 => "3",
    Six = 6 => "6",
    Twelve = 12 => "12",
    TwentyFour = 24 => "24",
    FortyEight = 48 => "48",
    NinetySix = 96 => "96",
    OneNinetyTwo = 192 => "192",
);
mission_budget_choices!(BudgetDepth, u8, Three;
    One = 1 => "1",
    Two = 2 => "2",
    Three = 3 => "3",
    Four = 4 => "4",
    Eight = 8 => "8",
    Sixteen = 16 => "16",
    ThirtyTwo = 32 => "32",
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MissionBudgetLimits {
    time: BudgetTime,
    turns: BudgetTurns,
    depth: BudgetDepth,
}
impl MissionBudgetLimits {
    fn payload(self) -> Value {
        json!({"version":1,"maxElapsedMs":self.time.number(),
               "maxTurns":self.turns.number(),"maxDepth":self.depth.number()})
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MissionBudgetBinding {
    project: String,
    revision: u64,
    profile: String,
    profile_version: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum MissionBudgetMode {
    #[default]
    Off,
    Pending,
    Applied(MissionBudgetBinding),
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MissionBudgetDraft {
    mode: MissionBudgetMode,
    limits: MissionBudgetLimits,
    invalid: bool,
    needs_reapply: bool,
}
impl MissionBudgetDraft {
    fn dirty(&self) -> bool { self.mode != MissionBudgetMode::Off }
    fn applied(&self) -> Option<&MissionBudgetBinding> {
        match &self.mode {
            MissionBudgetMode::Applied(binding) => Some(binding),
            _ => None,
        }
    }
    fn invalidate(&mut self) {
        if self.applied().is_some() {
            self.needs_reapply = true;
        }
    }
    fn edit(&mut self, field: &str, raw: &str) -> bool {
        let valid = match field {
            "mission-budget-time" => BudgetTime::parse(raw).map(|v| self.limits.time = v),
            "mission-budget-turns" => BudgetTurns::parse(raw).map(|v| self.limits.turns = v),
            "mission-budget-depth" => BudgetDepth::parse(raw).map(|v| self.limits.depth = v),
            _ => return false,
        }.is_some();
        self.mode = MissionBudgetMode::Pending;
        self.invalid = !valid;
        self.needs_reapply = false;
        valid
    }
    // Automatic stale hints are not new owner edits. The actual accepted
    // Start may still consume an identical submitted objective and intent.
    fn same_intent(&self, other: &Self) -> bool {
        self.mode == other.mode && self.limits == other.limits && self.invalid == other.invalid
    }
    // A successful exact v1 Start response is not itself a persisted-budget
    // projection. Check its existing authoritative workspace transaction and
    // newly returned native Mission before retiring an offered draft.
    fn accepted_start(&self, prior: &Workspace, after: &Workspace, objective: &str) -> Option<String> {
        let binding = self.applied()?;
        if prior.project_id != binding.project || prior.revision != binding.revision
            || !prior.mission_budget_v1 || !after.mission_budget_v1
            || after.project_id != binding.project
            || after.revision != binding.revision.checked_add(1)?
            || after.missions.len() != prior.missions.len().checked_add(1)?
        {
            return None;
        }
        let (mission, remaining) = after.missions.split_first()?;
        if mission.id.trim().is_empty()
            || prior.missions.iter().any(|old| old.id == mission.id)
            || remaining.iter().zip(&prior.missions).any(|(new, old)| new.id != old.id)
            || mission.objective != objective
            || mission.execution.is_none()
            || !mission.lead_profile.as_ref().is_some_and(|pin|
                pin.profile_id == binding.profile && pin.profile_version == binding.profile_version
                    && pin.runtime == "codex" && pin.current)
        {
            return None;
        }
        Some(mission.id.clone())
    }
}

const BUDGET_PENDING: &str = "Mission limits are pending. Apply them to the current native Lead or choose Off before Start.";
const BUDGET_INVALID: &str = "Choose valid Mission limits, then Apply, or choose Off before Start.";

#[derive(Default)]
pub struct Session {
    pub chat: chat::Chat,
    /// Presentation and transport selection only. Never grants workspace access.
    desktop: bool,
    pub data: Option<Workspace>,
    pub selected: Option<String>,
    pub profile: Option<String>,
    // Renderer-local unsent Start intent only; never attached to a Mission
    // after submission or carried across an access/project boundary.
    mission_budget: MissionBudgetDraft,
    /// None is an explicit primary-chat selection. Never silently substitute a
    /// different Mission when a bound readback no longer matches.
    pub supervisor_mission: Option<String>,
    pub panel: Panel,
    task_status_filter: TaskStatusFilter,
    pub notice: Option<String>,
    pub paired: bool,
    pub ready: bool,
    pub menu: bool,
    pub(crate) waiting_only: bool,
    // A presentation hint only: never store unsaved private text in the picker.
    pub(crate) offer_starters: bool,
    /// The mobile overlay never changes the desktop sidebar preference.
    pub nav: bool,
    pub collapsed: bool,
    pub inspect: bool,
    pub drafting: bool,
    // A denied or indeterminate revision cannot grant another Start. Keep Stop
    // and drafts available while the owner obtains a current readback.
    pub start_stale: bool,
    /// A revision hint never grants authority. Only a matching server
    /// readback may clear it, including when a request races another tab.
    pub pending_revision: Option<u64>,
}

// Request IDs differ on repeated clicks. Deduplicate only the exact Mission
// fence during its own request, never the whole workspace or a future Stop.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(PartialEq, Eq)]
struct StopTarget {
    project: String,
    mission: String,
    generation: u64,
    revision: u64,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct PendingStops(std::collections::BTreeMap<u32, StopTarget>);

#[cfg(any(target_arch = "wasm32", test))]
impl PendingStops {
    fn reserve(&mut self, s: &Session, sequence: u32) -> bool {
        let (Some(workspace), Some(mission)) = (&s.data, s.mission()) else {
            return false;
        };
        let target = StopTarget {
            project: workspace.project_id.clone(),
            mission: mission.id.clone(),
            generation: mission.generation,
            revision: mission.revision,
        };
        if self.0.values().any(|pending| pending == &target) {
            return false;
        }
        self.0.insert(sequence, target);
        true
    }

    fn release(&mut self, sequence: u32) {
        self.0.remove(&sequence);
    }
}

// Only known execution modes with owner-approved server eligibility can start.
fn eligible(profile: &ProfileRow) -> bool {
    profile.role.eq_ignore_ascii_case("lead")
        && profile.eligibility.as_ref().is_some_and(|e| {
            e.can_start
                && matches!(
                    (e.reason.as_str(), e.runtime.as_str()),
                    ("planning_only", "planning") | ("native_ready", "codex")
                )
        })
}
impl Session {
    pub fn deny_access(&mut self, action: &str, status: u16) {
        if self.desktop || status == 401 || matches!(action, "refresh" | "pair") {
            *self = Self {
                desktop: self.desktop,
                ready: true,
                ..Default::default()
            };
        }
        if status == 403 && !self.desktop {
            // Even a non-Start denial that retains pairing is an observed
            // access boundary. Keep any armed limits visibly pending.
            self.mission_budget.invalidate();
            self.notice =
                Some("Access denied. Check the pairing code or workspace permissions.".into());
        }
    }

    pub fn advisor_panel(&self) -> Option<&Value> {
        let w = self.data.as_ref()?;
        match &self.supervisor_mission {
            None => w.supervisor.as_ref().filter(|p| p["missionId"].is_null()),
            Some(id) => {
                let m = self.mission().filter(|m| &m.id == id)?;
                let panel = m.supervisor.as_ref()?;
                let thread = panel["threadId"].as_str()?;
                if panel["missionId"].as_str() != Some(id)
                    || panel["localOnly"] != true
                    || thread.trim().is_empty()
                    || w.supervisor
                        .as_ref()
                        .is_some_and(|p| p["threadId"] == thread)
                    || w.missions.iter().any(|other| {
                        other.id != *id
                            && other
                                .supervisor
                                .as_ref()
                                .is_some_and(|p| p["threadId"] == thread)
                    })
                {
                    return None;
                }
                Some(panel)
            }
        }
    }

    /// Do not carry text across permissions, source chats or supervisor generations.
    pub fn private_binding(&self) -> Option<(String, String, u64)> {
        let p = self.advisor_panel()?;
        if self.supervisor_mission.is_some() || p["localOnly"] == true {
            return None;
        }
        if p["enabled"] != true
            || p["pendingCancellation"].as_u64()? != 0
            || !self.allowed("supervisor.ask")
        {
            return None;
        }
        Some((
            p["threadId"].as_str()?.to_owned(),
            p["conversationId"].as_str()?.to_owned(),
            p["generation"].as_u64()?,
        ))
    }

    /// The channel is bound to a single paired workspace. Only accept the
    /// canonical decimal pair sent by the service; never parse it as JS f64.
    pub fn hint(&mut self, project: &str, id: &str, data: &str) -> bool {
        let Some(w) = &self.data else {
            return false;
        };
        if !self.paired || w.project_id != project || id != data || data.len() > 20 {
            return false;
        }
        let Ok(revision) = data.parse::<u64>() else {
            return false;
        };
        if revision.to_string() != data || revision <= self.pending_revision.unwrap_or(w.revision) {
            return false;
        }
        self.pending_revision = Some(revision);
        self.start_stale = true;
        self.mission_budget.invalidate();
        true
    }

    // Local presentation identity only. A new unsent chat is an open view
    // with a None selection, distinct from not displaying a chat at all.
    #[cfg(any(target_arch = "wasm32", test))]
    fn chat_readback_view(&self) -> Option<(String, Option<String>)> {
        if !self.paired || !self.chat.open {
            return None;
        }
        Some((
            self.data.as_ref()?.project_id.clone(),
            self.chat.selected.clone(),
        ))
    }

    // A completed workspace readback may repaint the same conversation
    // without discarding its live draft caret. A newer outstanding hint
    // or a different local view is not that same confirmed readback.
    #[cfg(any(target_arch = "wasm32", test))]
    fn same_current_chat_readback_view(&self, before: Option<&(String, Option<String>)>) -> bool {
        !self.start_stale
            && self.pending_revision.is_none()
            && before.is_some_and(|view| self.chat_readback_view().as_ref() == Some(view))
    }

    // Only compare complete, successfully fetched workspace projections. A
    // matching revision alone says nothing about capabilities or runtime data.
    #[cfg(any(target_arch = "wasm32", test))]
    fn unchanged_refresh(&self, snapshot: &Workspace) -> bool {
        self.ready
            && self.paired
            && self.notice.is_none()
            && !self.start_stale
            && self.pending_revision.is_none()
            && self.data.as_ref() == Some(snapshot)
    }

    pub fn receive(&mut self, snapshot: Workspace) -> bool {
        if self.data.as_ref().is_some_and(|old| {
            old.project_id != snapshot.project_id || old.revision > snapshot.revision
        }) {
            self.start_stale = true;
            self.mission_budget.invalidate();
            self.notice =
                Some("Readback no longer matches this workspace. Reload to reconnect.".into());
            return false;
        }
        if self
            .data
            .as_ref()
            .is_some_and(|old| old.revision != snapshot.revision)
        {
            self.chat.held = Default::default();
            self.chat.invalidate_local();
        }
        // Start an empty desktop in the direct coding composer. A refresh
        // must not steal the focus from a deliberate New mission draft.
        if self.desktop && self.data.is_none() && snapshot.missions.is_empty() {
            self.chat.open = true;
        }
        self.selected = self
            .selected
            .take()
            .filter(|id| snapshot.missions.iter().any(|row| row.id == *id))
            .or_else(|| snapshot.missions.first().map(|row| row.id.clone()));
        self.profile = self
            .profile
            .take()
            .filter(|id| {
                snapshot
                    .profiles
                    .iter()
                    .any(|row| row.id == *id && row.role.eq_ignore_ascii_case("lead"))
            })
            .or_else(|| {
                snapshot
                    .profiles
                    .iter()
                    .find(|p| eligible(p))
                    .or_else(|| {
                        snapshot
                            .profiles
                            .iter()
                            .find(|p| p.role.eq_ignore_ascii_case("lead"))
                    })
                    .map(|p| p.id.clone())
            });
        self.pending_revision = self.pending_revision.filter(|&rev| rev > snapshot.revision);
        self.start_stale = self.pending_revision.is_some();
        if !self.paired {
            self.mission_budget = MissionBudgetDraft::default();
            self.task_status_filter = TaskStatusFilter {
                epoch: self.task_status_filter.epoch.wrapping_add(1),
                ..Default::default()
            };
        }
        self.paired = true;
        self.ready = true;
        self.notice = None;
        self.data = Some(snapshot);
        self.invalidate_budget_if_needed();
        self.sync_task_status_filter();
        true
    }

    pub(crate) fn task_filter_scope(&self) -> Option<TaskFilterScope> {
        if !self.paired || !self.inspect || self.panel != Panel::Tasks || self.drafting {
            return None;
        }
        let mission = self.mission()?;
        Some(TaskFilterScope {
            project: self.data.as_ref()?.project_id.clone(),
            mission: mission.id.clone(),
            generation: mission.generation,
        })
    }

    pub(crate) fn sync_task_status_filter(&mut self) {
        let scope = self.task_filter_scope();
        if self.task_status_filter.scope != scope {
            self.task_status_filter = TaskStatusFilter {
                scope,
                choice: TaskStatusChoice::All,
                epoch: self.task_status_filter.epoch.wrapping_add(1),
            };
        }
    }

    pub(crate) fn task_filter_token(&self) -> Option<u64> {
        let scope = self.task_filter_scope()?;
        (self.task_status_filter.scope.as_ref() == Some(&scope))
            .then_some(self.task_status_filter.epoch)
    }

    pub(crate) fn task_status_choice(&self) -> TaskStatusChoice {
        let scope = self.task_filter_scope();
        if scope.is_some() && self.task_status_filter.scope == scope {
            self.task_status_filter.choice.clone()
        } else {
            TaskStatusChoice::All
        }
    }

    pub(crate) fn select_task_status(
        &mut self,
        scope: &TaskFilterScope,
        value: &str,
    ) -> bool {
        if self.task_filter_scope().as_ref() != Some(scope) {
            return false;
        }
        self.sync_task_status_filter();
        let Some(mission) = self.mission() else {
            return false;
        };
        let Some(choice) = TaskStatusChoice::options(mission, &self.task_status_filter.choice)
            .into_iter()
            .find(|choice| choice.value() == value)
        else {
            return false;
        };
        self.task_status_filter.choice = choice;
        true
    }

    pub fn mission(&self) -> Option<&MissionRow> {
        if self.chat.open {
            return None;
        }
        let id = self.selected.as_ref()?;
        self.data.as_ref()?.missions.iter().find(|m| &m.id == id)
    }

    pub fn current_profile(&self) -> Option<&ProfileRow> {
        let id = self.profile.as_ref()?;
        self.data
            .as_ref()?
            .profiles
            .iter()
            .find(|profile| &profile.id == id && profile.role.eq_ignore_ascii_case("lead"))
    }

    pub fn start_profile(&self) -> Result<&ProfileRow, &'static str> {
        if self.start_stale {
            return Err("Refresh the workspace before starting a mission.");
        }
        if !self.allowed("start") {
            return Err("Starting a mission is unavailable on this server.");
        }
        let p = self
            .current_profile()
            .ok_or("Create or restore a Lead in Profiles to start a mission.")?;
        if eligible(p) {
            return Ok(p);
        }
        Err(match p.eligibility.as_ref().map(|e| e.reason.as_str()) {
            Some("native_unbound") => {
                "No native runtime is connected. Choose a local planning Lead."
            }
            Some("unsupported_planning") => {
                "This configuration cannot run in local planning. Choose a compatible Lead."
            }
            Some("not_lead") => "This profile is not a Lead.",
            _ => "Start eligibility unavailable. Refresh the workspace or choose a different Lead.",
        })
    }

    fn budget_native_selected(&self) -> bool {
        self.ready && self.paired
            && self.data.as_ref().is_some_and(|w| w.mission_budget_v1)
            && self.current_profile().is_some_and(|p| p.eligibility.as_ref().is_some_and(|e| {
                e.can_start && e.reason == "native_ready" && e.runtime == "codex"
            }))
    }

    fn budget_binding(&self) -> Option<MissionBudgetBinding> {
        if !self.budget_native_selected() || self.pending_revision.is_some() {
            return None;
        }
        let workspace = self.data.as_ref()?;
        let profile = self.start_profile().ok()?;
        if workspace.project_id.trim().is_empty() || profile.id.trim().is_empty()
            || profile.version == 0
            || workspace.profiles.iter().filter(|row| row.id == profile.id).count() != 1
        {
            return None;
        }
        Some(MissionBudgetBinding {
            project: workspace.project_id.clone(), revision: workspace.revision,
            profile: profile.id.clone(), profile_version: profile.version,
        })
    }
    fn invalidate_budget_if_needed(&mut self) {
        if self.mission_budget.applied().is_some()
            && self.mission_budget.applied() != self.budget_binding().as_ref()
        {
            self.mission_budget.invalidate();
        }
    }
    fn budget_visible(&self) -> bool {
        self.paired && (self.budget_native_selected() || self.mission_budget.dirty())
    }
    fn budget_can_apply(&self) -> bool {
        !self.mission_budget.invalid && self.budget_binding().is_some()
    }
    fn apply_budget(&mut self) -> bool {
        if self.mission_budget.invalid {
            return false;
        }
        let Some(binding) = self.budget_binding() else { return false };
        self.mission_budget.mode = MissionBudgetMode::Applied(binding);
        self.mission_budget.needs_reapply = false;
        true
    }
    fn budget_selection(&self) -> Result<Option<MissionBudgetLimits>, &'static str> {
        match &self.mission_budget.mode {
            MissionBudgetMode::Off => Ok(None),
            _ if self.mission_budget.invalid => Err(BUDGET_INVALID),
            MissionBudgetMode::Applied(binding)
                if !self.mission_budget.needs_reapply && self.budget_binding().as_ref() == Some(binding) =>
            { Ok(Some(self.mission_budget.limits)) }
            _ => Err(BUDGET_PENDING),
        }
    }
    fn start_submit_ready(&self) -> bool {
        self.start_profile().is_ok() && self.budget_selection().is_ok()
    }
    fn budget_summary(&self) -> &'static str {
        match self.budget_selection() {
            Ok(None) => "Mission budget · Off",
            Ok(Some(_)) => "Mission budget · Applied to next Start",
            Err(_) => "Mission budget · Pending",
        }
    }
    fn budget_message(&self) -> &'static str {
        match self.budget_selection() {
            Ok(None) => "Off: Start uses the existing behavior without an optional budget.",
            Ok(Some(_)) => "The next Start will request these limits for this Lead. This is not an accepted or running Mission receipt.",
            Err(reason) => reason,
        }
    }

    pub fn supervisor_profiles(&self) -> impl Iterator<Item = &ProfileRow> {
        let eligible = self
            .advisor_panel()
            .and_then(|p| p["availableProfileIds"].as_array());
        self.data
            .iter()
            .flat_map(|w| &w.profiles)
            .filter(move |row| {
                row.role == "supervisor"
                    && eligible.is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(&row.id)))
            })
    }

    pub fn allowed(&self, action: &str) -> bool {
        self.data
            .as_ref()
            .is_some_and(|w| w.capabilities.iter().any(|a| a == action))
    }

    pub fn command(
        &self,
        request_id: String,
        action: &str,
        text: &str,
    ) -> Result<Command, &'static str> {
        let workspace = self.data.as_ref().ok_or("Pair with the workspace first.")?;
        if !self.allowed(action) {
            return Err("This action is not available in this workspace.");
        }
        let mut command = Command {
            request_id,
            action: action.into(),
            project_id: workspace.project_id.clone(),
            mission_id: None,
            generation: None,
            expected_revision: Some(workspace.revision),
            payload: json!({}),
        };
        match action {
            "profile.preflight" => {
                let p = self
                    .checkable_lead()
                    .ok_or("Select a saved Codex or Claude Lead.")?;
                if self.start_stale {
                    return Err("Refresh the workspace before checking this Lead.");
                }
                command.payload = json!({"profileId":p.id,"profileVersion":p.version});
            }
            "start" => {
                let p = self.start_profile()?;
                if text.trim().is_empty() {
                    return Err("Describe your objective.");
                }
                // Match SLP's text predicate on the original UTF-8 bytes.
                // A valid objective is sent unchanged, not trimmed or rewritten.
                if text.len() > 4096 {
                    return Err("Mission objectives must be at most 4096 UTF-8 bytes. Shorten the objective and try again.");
                }
                if text.contains('\0') {
                    return Err("Mission objectives cannot contain NUL characters.");
                }
                command.payload =
                    json!({"objective":text,"profileId":p.id,"profileVersion":p.version});
                if let Some(limits) = self.budget_selection()? {
                    command.payload["budget"] = limits.payload();
                }
            }
            "stop" | "mission.approval" => {
                let m = self.mission().ok_or("Choose a mission.")?;
                if action == "mission.approval" {
                    let gate = m
                        .execution
                        .as_ref()
                        .filter(|r| r.phase == "awaiting_approval" && !self.start_stale)
                        .and_then(|r| r.approval.as_ref())
                        .ok_or("Refresh to check the current approval.")?;
                    let allow = match text {
                        "allow" => true,
                        "decline" => false,
                        _ => return Err("Choose Approve or Decline."),
                    };
                    command.payload = json!({"id":gate.id,"allow":allow});
                }
                command.mission_id = Some(m.id.clone());
                command.generation = Some(m.generation);
                command.expected_revision = Some(m.revision);
            }
            "supervisor.attach" => {
                let pane = self.advisor_panel().ok_or("No chat selected.")?;
                command.mission_id = self.supervisor_mission.clone();
                if pane["attached"] != false {
                    return Err("Another Supervisor is already attached.");
                }
                let thread = pane["threadId"].as_str().ok_or("No authorized chat.")?;
                let profile = self
                    .supervisor_profiles()
                    .find(|row| row.id == text)
                    .ok_or("Choose a Supervisor profile first.")?;
                command.generation = Some(0);
                command.payload = json!({"threadId":thread,"profileId":profile.id});
            }
            "supervisor.ask" | "supervisor.enable" | "supervisor.disable" | observation::ACTION => {
                let pane = self.advisor_panel().ok_or("No supervisor is attached.")?;
                if pane["attached"] == false {
                    return Err("No supervisor is attached.");
                }
                command.mission_id = self.supervisor_mission.clone();
                let thread = pane["threadId"].as_str().ok_or("No thread grant.")?;
                command.generation =
                    Some(pane["generation"].as_u64().ok_or("Missing generation.")?);
                command.payload = json!({"threadId":thread});
                if action == "supervisor.enable" && pane["profileAvailable"] != true {
                    return Err("The attached Supervisor profile is no longer current.");
                }
                if action == "supervisor.enable" && pane["pendingCancellation"].as_u64() != Some(0)
                {
                    return Err("Waiting for the previous generation to stop.");
                }
                if action == observation::ACTION {
                    command.payload["observe"] = json!(observation::consent(self, pane, text)?);
                }
                if action == "supervisor.ask" {
                    self.private_binding()
                        .ok_or("This Supervisor is unavailable or still cancelling.")?;
                    if text.trim().is_empty() {
                        return Err("Enter a question.");
                    }
                    command.payload["text"] = Value::String(text.into());
                }
            }
            _ => return Err("Unsupported command."),
        }
        Ok(command)
    }

    pub fn render(&self) -> String {
        view::page(self).into_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::TaskRow;

    #[test]
    fn mission_approval_targets_only_the_current_authoritative_request() {
        let mut s = state();
        let w = s.data.as_mut().unwrap();
        w.capabilities.push("mission.approval".into());
        let m = &mut w.missions[0];
        s.selected = Some(m.id.clone());
        m.execution = Some(dreaming_ui_contract::ExecutionRow {
            phase: "awaiting_approval".into(),
            approval: Some(dreaming_ui_contract::MissionApproval {
                id: "gate%3A1".into(),
                summary: "review\n<script>".into(),
            }),
            ..Default::default()
        });
        let (id, rev, generation) = (m.id.clone(), m.revision, m.generation);
        let c = s
            .command("uuid".into(), "mission.approval", "decline")
            .unwrap();
        assert_eq!(
            (c.mission_id, c.expected_revision, c.generation),
            (Some(id), Some(rev), Some(generation))
        );
        assert_eq!(c.payload, json!({"id":"gate%3A1","allow":false}));
        assert!(s.render().contains("review\n&lt;script&gt;"));
        s.start_stale = true;
        assert!(s
            .command("uuid".into(), "mission.approval", "allow")
            .is_err());
        assert!(!s.render().contains("gate%3A1"));
    }

    fn planning() -> dreaming_ui_contract::Eligibility {
        dreaming_ui_contract::Eligibility {
            can_start: true,
            reason: "planning_only".into(),
            runtime: "planning".into(),
            ..Default::default()
        }
    }
    fn state() -> Session {
        let mut s = Session::default();
        let mut w = Workspace {
            project_id: "p%3A1".into(),
            project_path: r"C:\Dự án\hello & world".into(),
            revision: 12,
            capabilities: vec!["start".into(), "stop".into()],
            profiles: vec![ProfileRow {
                id: "lead@1".into(),
                role: "Lead".into(),
                version: 9,
                eligibility: Some(planning()),
                ..Default::default()
            }],
            ..Default::default()
        };
        w.missions.push(MissionRow {
            id: "a/β%3A".into(),
            revision: 8,
            generation: 4,
            objective: "<script>bad()</script>".into(),
            tasks: vec![TaskRow {
                title: "safe & sound".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        assert!(s.receive(w));
        s
    }

    #[test]
    fn changed_workspace_readback_retains_saved_and_new_chat_draft_view() {
        for selected in [Some("saved/β".to_owned()), None] {
            let mut s = state();
            s.chat.open = true;
            s.chat.selected = selected.clone();
            s.selected = None;
            let text = "unsent β🦀 follow-up";
            let caret = (1, 8, "backward".to_owned());
            s.chat.drafts.insert(selected.clone(), text.into());
            s.chat.draft_positions.insert(selected.clone(), caret.clone());
            let before = s.chat_readback_view();
            assert_eq!(before, Some(("p%3A1".into(), selected.clone())));

            // Not an unchanged refresh: the accepted readback will replace
            // the DOM, but it has not replaced the user's displayed chat.
            let mut changed = s.data.clone().unwrap();
            changed.revision += 1;
            changed.missions[0].objective = "Newly observed mission state".into();
            assert!(!s.unchanged_refresh(&changed));
            assert!(s.receive(changed));
            assert!(s.same_current_chat_readback_view(before.as_ref()));
            assert_eq!(s.chat.drafts.get(&selected).map(String::as_str), Some(text));
            assert_eq!(s.chat.draft_positions.get(&selected), Some(&caret));
        }
    }

    #[test]
    fn only_a_current_readback_of_the_same_local_chat_view_is_retained() {
        let mut s = state();
        assert_eq!(s.chat_readback_view(), None);
        s.chat.open = true;
        s.chat.selected = Some("first".into());
        let before = s.chat_readback_view();

        // A still-pending revision is not a current readback yet.
        assert!(s.hint("p%3A1", "13", "13"));
        let old = s.data.clone().unwrap();
        assert!(s.receive(old));
        assert!(!s.same_current_chat_readback_view(before.as_ref()));
        let mut current = s.data.clone().unwrap();
        current.revision = 13;
        assert!(s.receive(current));
        assert!(s.same_current_chat_readback_view(before.as_ref()));

        s.chat.selected = Some("second".into());
        assert!(!s.same_current_chat_readback_view(before.as_ref()));
        s.chat.selected = None;
        assert!(!s.same_current_chat_readback_view(before.as_ref()));
        s.chat.open = false;
        assert!(!s.same_current_chat_readback_view(before.as_ref()));
    }

    #[test]
    fn stop_reservation_tracks_each_exact_mission_fence_not_the_workspace_revision() {
        let mut s = state();
        let mut pending = PendingStops::default();
        assert!(pending.reserve(&s, 11));
        s.data.as_mut().unwrap().revision += 1;
        s.start_stale = true;
        assert!(!pending.reserve(&s, 12));
        let mut changed = s.data.clone().unwrap();
        changed.missions[0].generation += 1;
        s.data = Some(changed);
        assert!(pending.reserve(&s, 12));
        s.data.as_mut().unwrap().missions[0].generation -= 1;
        s.data.as_mut().unwrap().missions[0].revision += 1;
        assert!(pending.reserve(&s, 13));
        s.data.as_mut().unwrap().missions[0].revision -= 1;
        s.data.as_mut().unwrap().project_id.push_str("-other");
        assert!(pending.reserve(&s, 14));
        assert!(!pending.reserve(&state(), 15));
        pending.release(11);
        assert!(pending.reserve(&state(), 15));
        assert!(!pending.reserve(&s, 16));
    }

    #[test]
    fn concurrent_stops_release_only_their_own_target_and_allow_retries() {
        let mut s = state();
        let mut pending = PendingStops::default();
        let other = MissionRow {
            id: "other".into(),
            ..s.mission().unwrap().clone()
        };
        s.data.as_mut().unwrap().missions.push(other);
        assert!(pending.reserve(&s, 1));
        s.selected = Some("other".into());
        assert!(pending.reserve(&s, 2));
        assert!(!pending.reserve(&state(), 3));
        pending.release(2);
        assert!(pending.reserve(&s, 3));
        pending.release(1);
        assert!(!pending.reserve(&s, 4));
        assert!(pending.reserve(&state(), 4));
        assert!(!pending.reserve(&Session::default(), 5));
    }

    #[test]
    fn status_consent_uses_its_own_scope_and_never_fabricates_sources() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        let id = s.selected.clone().unwrap();
        let w = s.data.as_mut().unwrap();
        w.capabilities.push(observation::ACTION.into());
        let mut panel = json!({"missionId":id, "threadId":"opaque", "localOnly":true, "attached":true,
            "enabled":true,"pendingCancellation":0,"generation":13,"profileAvailable":true,
            "canObserveMission":true,"observingMission":false});
        w.missions[0].supervisor = Some(panel.clone());
        let request = |s: &Session, text: &str| s.command("r".into(), observation::ACTION, text);
        assert!(request(&s, "allow").is_err());
        s.supervisor_mission = Some(id.clone());
        let cmd = request(&s, "allow").unwrap();
        assert_eq!(
            (cmd.mission_id, cmd.generation, cmd.expected_revision),
            (Some(id.clone()), Some(13), Some(12))
        );
        assert_eq!(cmd.payload, json!({"threadId":"opaque","observe":true}));
        assert!(request(&s, "revoke").is_err());
        s.start_stale = true;
        assert!(request(&s, "allow").is_err());
        s.start_stale = false;
        panel["observingMission"] = json!(true);
        panel["enabled"] = json!(false);
        let event = json!({"target":{"threadId":"opaque","missionId":id,"agentId":"slp.local"},
            "cursor":7,"atMs":1760000000000u64,"sourceId":"safe & visible","kind":"missionStatus","status":"planning"});
        let mut unrelated = event.clone();
        unrelated["target"]["missionId"] = json!("someone-else");
        unrelated["sourceId"] = json!("do not show");
        panel["observations"] = json!([event, unrelated]);
        s.data.as_mut().unwrap().missions[0].supervisor = Some(panel.clone());
        assert!(request(&s, "allow").is_err());
        assert_eq!(
            request(&s, "revoke").unwrap().payload,
            json!({"threadId":"opaque","observe":false})
        );
        let html = s.render();
        assert!(html.contains("Paused") && html.contains("safe &amp; visible"));
        assert!(!html.contains("do not show"));
        panel["observingMission"] = json!(false);
        s.data.as_mut().unwrap().missions[0].supervisor = Some(panel);
        assert!(!s.render().contains("safe &amp; visible"));
        assert!(request(&s, "allow").is_err());
    }

    #[test]
    fn pending_hint_hides_status_until_an_authoritative_revision_without_rebinding() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        s.supervisor_mission = s.selected.clone();
        let mut w = s.data.clone().unwrap();
        w.capabilities.push(observation::ACTION.into());
        let target = json!({"threadId":"local-one","missionId":s.selected,"agentId":"slp.local"});
        w.missions[0].supervisor = Some(
            json!({"missionId":s.selected,"threadId":"local-one","generation":5,
            "localOnly":true,"attached":true,"enabled":true,"pendingCancellation":0,"profileAvailable":true,
            "canObserveMission":true,"observingMission":true,"observations":[{
            "target":target,"kind":"missionStatus","status":"planning","sourceId":"planning-private",
            "atMs":1234567890000u64,"cursor":7}]}),
        );
        assert!(s.receive(w.clone()));
        assert!(s.render().contains("planning-private"));
        assert!(s.render().contains("Recording local"));
        assert!(s.hint("p%3A1", "14", "14"));
        for _ in 0..2 {
            let html = s.render();
            assert!(html.contains("Refresh to confirm status access"));
            assert!(!html.contains("planning-private") && !html.contains("Recording local"));
            assert!(s.command("r".into(), observation::ACTION, "allow").is_err());
            let revoke = s
                .command("r".into(), observation::ACTION, "revoke")
                .unwrap();
            assert_eq!(
                revoke.payload,
                json!({"observe":false,"threadId":"local-one"})
            );
            assert_eq!(revoke.expected_revision, Some(w.revision));
            assert_eq!(
                s.command("r".into(), "stop", "").unwrap().expected_revision,
                Some(8)
            );
            w.revision += 1;
            assert!(s.receive(w.clone()));
        }
        assert!(s.render().contains("planning-private"));
        s.start_stale = true; // command returned 409 while the channel was offline
        assert!(!s.render().contains("planning-private"));
        w.revision += 1;
        w.missions[0].supervisor.as_mut().unwrap()["observingMission"] = json!(false);
        assert!(s.receive(w));
        assert!(!s.render().contains("planning-private"));
        assert!(s.render().contains("Allow status updates"));
    }

    #[test]
    fn start_pins_server_profile_and_workspace_revision() {
        let s = state();
        let c = s.command("r".into(), "start", "Build an app").unwrap();
        assert_eq!(
            c.payload,
            json!({"objective":"Build an app","profileId":"lead@1","profileVersion":9})
        );
        assert_eq!(c.expected_revision, Some(12));
        assert!(c.generation.is_none());
        assert!(s.command("r".into(), "start", " \n ").is_err());
    }

    #[test]
    fn stop_uses_exact_target_revision_not_project_revision() {
        let mut s = state();
        let c = s.command("r".into(), "stop", "").unwrap();
        assert_eq!(c.mission_id.as_deref(), Some("a/β%3A"));
        assert_eq!((c.generation, c.expected_revision), (Some(4), Some(8)));
        s.data.as_mut().unwrap().capabilities.clear();
        assert!(s.command("r".into(), "stop", "").is_err());
    }

    #[test]
    fn refresh_can_reuse_only_the_entire_current_authorized_view() {
        let mut s = state();
        let original = s.data.clone().unwrap();
        assert!(s.unchanged_refresh(&original));

        let mut changed = original.clone();
        changed.capabilities.clear();
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.missions[0].status = "stopped".into();
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.supervisor = Some(json!({"enabled": false}));
        assert!(!s.unchanged_refresh(&changed));
        // Router observations can expire without any SQLite revision change.
        let mut changed = original.clone();
        changed.router = Some(json!({"source":"cockpit-tools","status":"stale"}));
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.notice = Some("Runtime offline".into());
        assert!(!s.unchanged_refresh(&changed));
        let mut changed = original.clone();
        changed.profiles[0].eligibility = None;
        assert!(!s.unchanged_refresh(&changed));

        s.notice = Some("Access denied.".into());
        assert!(!s.unchanged_refresh(&original));
        s.notice = None;
        s.start_stale = true;
        assert!(!s.unchanged_refresh(&original));
        s.start_stale = false;
        assert!(s.hint("p%3A1", "13", "13"));
        assert!(!s.unchanged_refresh(&original));
        s.deny_access("refresh", 403);
        assert!(!s.unchanged_refresh(&original));
    }

    #[test]
    fn revision_hint_is_monotonic_scoped_and_never_a_snapshot() {
        let mut s = state();
        for value in [
            "",
            "0",
            "12",
            "13 ",
            " 13",
            "+13",
            "013",
            "-1",
            "13.0",
            "hello",
            "18446744073709551616",
        ] {
            assert!(!s.hint("p%3A1", value, value));
        }
        assert!(!s.hint("p%3A1", "14", "13"));
        assert!(!s.hint("q", "13", "13"));
        assert!(s.start_profile().is_ok());
        let before = s.data.clone().unwrap();
        assert!(s.hint("p%3A1", "14", "14"));
        assert!(!s.hint("p%3A1", "14", "14"));
        assert!(!s.hint("p%3A1", "13", "13"));
        assert!(s.command("s".into(), "start", "new").is_err());
        assert_eq!(
            s.command("r".into(), "stop", "").unwrap().expected_revision,
            Some(8)
        );
        assert_eq!(s.data.as_ref().unwrap(), &before);
        let mut reply = before;
        reply.revision = 13;
        assert!(s.receive(reply.clone()));
        assert!(s.start_stale);
        assert_eq!(s.pending_revision, Some(14));
        reply.revision = 14;
        assert!(s.receive(reply));
        assert!(s.start_profile().is_ok());
        assert_eq!(s.pending_revision, None);
        let max = u64::MAX.to_string();
        assert!(s.hint("p%3A1", &max, &max));
        s.deny_access("refresh", 403);
        assert!(!s.hint("p%3A1", &max, &max));
        assert_eq!(s.pending_revision, None);
    }

    #[test]
    fn refuses_stale_or_different_project() {
        let mut s = state();
        let mut old = s.data.clone().unwrap();
        old.revision -= 1;
        assert!(!s.receive(old));
        let mut wrong = s.data.clone().unwrap();
        wrong.project_id = "other".into();
        assert!(!s.receive(wrong));
        assert_eq!(s.data.as_ref().unwrap().revision, 12);
        assert!(s.command("s".into(), "stop", "").is_ok());
        s.selected = None;
        assert!(s.command("r".into(), "start", "Plan").is_err());
        assert!(s.render().contains(r#"<button class="primary" disabled"#));
        assert!(s.receive(s.data.clone().unwrap()));
        assert!(s.command("r".into(), "start", "Plan").is_ok());
    }

    #[test]
    fn markup_escapes_real_user_content_and_empty_state_does_not_fabricate_activity() {
        let html = state().render();
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("safe &amp; sound"));
        let mut s = Session::default();
        s.receive(Workspace::default());
        assert!(!s.render().contains("Running"));
        assert!(s.render().contains("New mission"));
    }

    #[test]
    fn pooled_quota_uses_capacity_and_never_marks_unknown_as_zero() {
        let mut s = state();
        s.panel = Panel::Router;
        s.inspect = true;
        s.data.as_mut().unwrap().router = Some(
            json!({"quota":{"data":{"scope":"api_key_account_pool","fiveHour":{"remainingPercent":150,"capacityPercent":300,"remainingBasisPoints":5000},"weekly":{"capacityPercent":0,"remainingBasisPoints":null}},"stale":true}}),
        );
        let page = s.render();
        assert!(page.contains("50.00%"));
        assert!(page.contains("Unknown"));
        assert!(page.contains("Stale"));
        assert!(!page.contains("150.00%"));
    }
    #[test]
    fn desktop_recovery_never_grants_access_or_requests_a_browser_code() {
        let mut s = Session {
            desktop: true,
            ..Default::default()
        };
        assert!(!s.paired && !s.allowed("start"));
        assert!(s.render().contains("Checking workspace"));
        for (action, status) in [("refresh", 401), ("refresh", 403), ("stop", 403)] {
            assert!(s.receive(state().data.unwrap()));
            assert!(s.allowed("stop"));
            s.inspect = true;
            s.deny_access(action, status);
            assert!(s.data.is_none() && !s.paired && !s.inspect && !s.allowed("stop"));
            let page = s.render();
            assert!(page.contains("local workspace") && page.contains("data-action=\"refresh\""));
            assert!(!page.contains("pair") && !page.contains("token") && !page.contains("Dự án"));
        }
    }

    #[test]
    fn readback_denial_clears_cached_authority_and_private_views() {
        for (action, status) in [("refresh", 403), ("pair", 403), ("stop", 401)] {
            let mut s = state();
            s.inspect = true;
            s.menu = true;
            s.drafting = true;
            s.deny_access(action, status);
            assert!(s.data.is_none() && !s.paired && !s.inspect && !s.menu && !s.drafting);
            assert!(!s.allowed("start"));
            assert!(s.render().contains("Connect this browser"));
            assert!(!s.render().contains("safe &amp; sound"));
        }
        let mut s = state();
        s.deny_access("stop", 403);
        assert!(s.paired && s.data.is_some());
        assert!(s.notice.unwrap().contains("Access denied"));
    }

    #[test]
    fn supervisor_drafts_require_the_exact_chat_conversation_and_generation() {
        let mut s = state();
        s.data
            .as_mut()
            .unwrap()
            .capabilities
            .push("supervisor.ask".into());
        let p = json!({"threadId":"a","conversationId":"b","generation":4,"enabled":true,"pendingCancellation":0});
        s.data.as_mut().unwrap().supervisor = Some(p.clone());
        let before = s.private_binding();
        assert!(before.is_some());
        for (key, new) in [
            ("threadId", json!("X")),
            ("conversationId", json!("Y")),
            ("generation", json!(6)),
            ("pendingCancellation", json!(1)),
            ("enabled", json!(false)),
        ] {
            let mut changed = p.clone();
            changed[key] = new;
            s.data.as_mut().unwrap().supervisor = Some(changed);
            assert_ne!(before, s.private_binding());
        }
        assert!(s.command("r".into(), "supervisor.ask", "Private").is_err());
    }
    #[test]
    fn supervisor_is_not_a_mission_and_uses_only_granted_chat_and_profile() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        let w = s.data.as_mut().unwrap();
        w.supervisor = Some(
            json!({"threadId":"%3Aβ","attached":false,"ceiling":[],"availableProfileIds":["advisor"]}),
        );
        w.profiles.push(ProfileRow {
            id: "advisor".into(),
            name: "Local advisory".into(),
            role: "supervisor".into(),
            ..Default::default()
        });
        w.capabilities.push("supervisor.attach".into());
        assert!(s
            .command("r".into(), "supervisor.attach", "lead@1")
            .is_err());
        let c = s
            .command("r".into(), "supervisor.attach", "advisor")
            .unwrap();
        assert_eq!(c.payload, json!({"threadId":"%3Aβ","profileId":"advisor"}));
        assert_eq!((c.generation, c.mission_id), (Some(0), None));
        assert!(s.render().contains("Attach Supervisor"));
        s.data.as_mut().unwrap().supervisor = Some(
            json!({"attached":true,"threadId":"A","generation":2,"enabled":false,"pendingCancellation":1,"profileAvailable":true}),
        );
        s.data
            .as_mut()
            .unwrap()
            .capabilities
            .push("supervisor.enable".into());
        assert!(s.command("r".into(), "supervisor.enable", "").is_err());
        assert!(!s.render().contains("Attach Supervisor"));
    }

    #[test]
    fn catalog_shows_evidence_not_an_inferred_native_launch() {
        let mut s = state();
        s.panel = Panel::Router;
        s.inspect = true;
        s.data.as_mut().unwrap().router = Some(json!({
            "instanceId":"router-01","refreshAt":90,
            "catalog":{"data":[{"id":"m<&","displayName":null,"ownedBy":"donor","capabilities":["text"],"reasoningEfforts":["high"],"contextLength":2048}]},
            "quota":{"data":{"scope":"api_key_account_pool","updatedAt":82,"missingAccountCount":2,"weekly":{"remainingPercent":152,"capacityPercent":300,"remainingBasisPoints":5066}}},
            "usage":{"data":{"range":"week","updatedAtMs":81500,"inputTokens":44,"outputTokens":23}}}));
        let html = s.render();
        for label in [
            "router-01",
            "90",
            "m&lt;&amp;",
            "donor",
            "text",
            "high",
            "2048",
            "82",
            "Missing accounts: 2",
            "152 of 300",
            "50.66%",
            "week",
            "81500",
            "44",
            "23",
        ] {
            assert!(html.contains(label), "missing {label}");
        }
        assert!(!html.contains("Launch model"));
    }
    #[test]
    fn no_router_does_not_fabricate_telemetry_or_a_run() {
        let mut s = state();
        s.panel = Panel::Router;
        s.inspect = true;
        s.data.as_mut().unwrap().router = Some(
            json!({"schemaVersion":1,"source":"cockpit-tools","status":"unconfigured","pin":null}),
        );
        let html = s.render();
        assert!(html.contains("No Cockpit router configured"));
        assert!(!html.contains("Active run"));
        assert!(!html.contains("progress"));
        assert!(!html.contains("<article>"));
        s.data.as_mut().unwrap().router = Some(
            json!({"status":"offline","instanceId":"a","pin":{"requested":"X","effective":"Y","execution":"router_api","reasoning":"high","observedAt":30}}),
        );
        let html = s.render();
        for label in [
            "offline",
            "Active run",
            "Requested · X",
            "Catalog alias: <code>Y</code>",
            "Actual model and provider used: Unknown.",
            "Pinned · 30",
        ] {
            assert!(html.contains(label));
        }
    }
    #[test]
    fn changed_lead_role_reselects_an_authorized_alternative_or_disables_start() {
        let mut s = state();
        let mut w = s.data.clone().unwrap();
        w.profiles[0].role = "engineer".into();
        w.profiles.push(ProfileRow {
            id: "fallback".into(),
            role: "lead".into(),
            version: 3,
            eligibility: Some(planning()),
            ..Default::default()
        });
        w.revision += 1;
        assert!(s.receive(w.clone()));
        assert_eq!(s.profile.as_deref(), Some("fallback"));
        let c = s.command("test".into(), "start", "Plan").unwrap();
        assert_eq!(c.payload["profileId"], "fallback");
        assert_eq!(c.payload["profileVersion"], 3);
        w.profiles[1].role = "reviewer".into();
        w.revision += 1;
        assert!(s.receive(w));
        s.selected = None;
        assert!(s.profile.is_none());
        assert!(s.render().contains("No Lead profile"));
        assert!(s.render().contains(r#"<button class="primary" disabled"#));
        assert!(s.command("test".into(), "start", "Plan").is_err());
    }
    #[test]
    fn task_and_staging_histories_keep_scope_order_and_do_not_infer_acceptance() {
        use dreaming_ui_contract::ReviewRow;
        let mut s = state();
        let m = &mut s.data.as_mut().unwrap().missions[0];
        let first = ReviewRow {
            round: 1,
            decision: "request_changes".into(),
            finding: Some("<script>private()</script>".into()),
            commit: "first-head".into(),
            attempt_id: "a%3A".into(),
            ..Default::default()
        };
        let second = ReviewRow {
            round: 2,
            decision: "interrupted".into(),
            reason: Some("quota".into()),
            receipt_digests: vec!["quota-digest".into()],
            ..Default::default()
        };
        let third = ReviewRow {
            round: 3,
            decision: "pass".into(),
            commit: "next-head".into(),
            ..Default::default()
        };
        m.tasks[0].reviews = vec![first, second, third.clone()];
        m.reviews = vec![ReviewRow {
            decision: "unresolved".into(),
            commit: "staging-head".into(),
            ..Default::default()
        }];
        let html = s.render();
        assert!(!html.contains("Lead accepted"));
        assert!(html.contains("Reviewer passed · no Lead acceptance confirmed"));
        assert!(html.contains("Quota interrupted the review. No verdict."));
        assert!(html.contains("&lt;script&gt;private()&lt;/script&gt;"));
        assert!(!html.contains("<script>"));
        let (stage, task) = html.split_once("Task reviews").unwrap();
        assert!(stage.contains("staging-head") && !stage.contains("first-head"));
        assert!(task.contains("a%3A") && !task.contains("staging-head"));
        assert!(task.find("first-head").unwrap() < task.find("quota-digest").unwrap());
        assert!(task.find("quota-digest").unwrap() < task.find("next-head").unwrap());
        s.data.as_mut().unwrap().missions[0].tasks[0].reviews[2].accepted = true;
        assert_eq!(s.render().matches("Lead accepted").count(), 1);
    }

    #[test]
    fn selection_prefers_eligible_and_keeps_explicit_unavailable_choices() {
        let mut s = state();
        let mut w = s.data.take().unwrap();
        w.missions.clear();
        w.profiles.insert(
            0,
            ProfileRow {
                role: "lead".into(),
                id: "native".into(),
                eligibility: Some(dreaming_ui_contract::Eligibility {
                    can_start: false,
                    reason: "native_unbound".into(),
                    runtime: "codex".into(),
                    requested_grants: 2,
                    requested_skills: 3,
                }),
                ..Default::default()
            },
        );
        s.profile = Some("removed".into());
        assert!(s.receive(w.clone()));
        assert_eq!(s.start_profile().unwrap().id, "lead@1");
        s.profile = Some("native".into());
        assert!(s.receive(w.clone()));
        assert_eq!(s.current_profile().unwrap().id, "native");
        assert!(s.command("r".into(), "start", "Plan").is_err());
        let rendered = s.render();
        assert!(rendered.contains("No native runtime is connected"));
        assert!(rendered.contains("Permissions: 2 · Skills: 3"));
        assert!(rendered.contains(r#"<button class="primary" disabled"#));
        for gate in [
            None,
            Some(dreaming_ui_contract::Eligibility {
                reason: "future_reason".into(),
                ..planning()
            }),
        ] {
            w.profiles[0].eligibility = gate;
            assert!(s.receive(w.clone()));
            assert!(s.start_profile().is_err());
            assert!(s.command("r".into(), "start", "Plan").is_err());
            assert!(s.render().contains("Start eligibility unavailable"));
        }
    }

    #[test]
    fn a_historical_pin_never_follows_the_latest_row_or_blocks_stop() {
        let mut s = state();
        assert!(s.command("r".into(), "stop", "").is_ok());
        assert!(s.render().contains("No verified Lead pin available"));
        s.data.as_mut().unwrap().missions[0].lead_profile =
            Some(dreaming_ui_contract::RunProfileView {
                profile_id: "lead@1".into(),
                profile_version: 2,
                runtime: "planning".into(),
                provider: "local".into(),
                model: "unavailable".into(),
                requested_reasoning: None,
                permission_mode: "supervised".into(),
                manifest_digest: "&digest".into(),
                current: false,
            });
        let html = s.render();
        assert!(html.contains("lead@1 · v2") && html.contains("No longer selectable"));
        assert!(html.contains("&amp;digest") && !html.contains("lead@1 · v9"));
        assert!(html.contains("No provider, tool grants or prompt delivery"));
        assert!(s.command("r".into(), "stop", "").is_ok());
    }

    #[test]
    fn historical_native_lead_shows_only_requested_reasoning_with_three_states() {
        use dreaming_ui_contract::{RequestedReasoning, RunProfileView};
        for (reason, expectation) in [
            (None, "Requested reasoning · Not recorded"),
            (Some(RequestedReasoning::Unset), "Requested reasoning · Not set"),
            (Some(RequestedReasoning::Selected("high <β>".into())),
                "Requested reasoning · <bdi>high &lt;β&gt;</bdi>"),
        ] {
            let mut s = state();
            s.data.as_mut().unwrap().missions[0].lead_profile = Some(RunProfileView {
                profile_id: "lead@1".into(),
                profile_version: 2,
                runtime: "codex".into(),
                provider: "codex".into(),
                model: "fixture".into(),
                requested_reasoning: reason,
                permission_mode: "ask".into(),
                manifest_digest: "&digest".into(),
                current: false,
            });
            let html = s.render();
            assert!(html.contains(expectation), "{expectation}: {html}");
            assert!(html.contains("lead@1 · v2") && html.contains("No longer selectable"));
            assert!(html.contains("Effective permissions and model delivery are unconfirmed."));
            assert!(!html.contains("high <β>") && !html.contains("Effective reasoning"));
            assert!(s.command("r".into(), "stop", "").is_ok());
        }
        // The existing verified planning pin does not display native effort.
        let mut s = state();
        s.data.as_mut().unwrap().missions[0].lead_profile = Some(RunProfileView {
            runtime: "planning".into(),
            requested_reasoning: None,
            ..Default::default()
        });
        assert!(!s.render().contains("Requested reasoning"));
    }

    #[test]
    fn mission_advisor_uses_its_own_binding_and_never_falls_back() {
        let mut s = state();
        s.panel = Panel::Supervisor;
        s.inspect = true;
        let w = s.data.as_mut().unwrap();
        w.capabilities.extend(
            [
                "supervisor.attach",
                "supervisor.enable",
                "supervisor.disable",
                "supervisor.ask",
            ]
            .map(String::from),
        );
        w.profiles.push(ProfileRow {
            id: "local-advice".into(),
            role: "supervisor".into(),
            ..Default::default()
        });
        w.supervisor = Some(
            json!({"attached":true,"threadId":"primary","conversationId":"private-primary","enabled":true,"pendingCancellation":0,"generation":7}),
        );
        let id = w.missions[0].id.clone();
        w.missions[0].supervisor = Some(
            json!({"missionId":id,"threadId":"opaque%3Aβ","localOnly":true,"attached":false,"availableProfileIds":["local-advice"]}),
        );
        assert!(s.private_binding().is_some());
        assert!(s
            .command("p".into(), "supervisor.disable", "")
            .unwrap()
            .mission_id
            .is_none());
        s.supervisor_mission = Some(id.clone());
        let c = s
            .command("a".into(), "supervisor.attach", "local-advice")
            .unwrap();
        assert_eq!(c.mission_id.as_ref(), Some(&id));
        assert_eq!((c.expected_revision, c.generation), (Some(12), Some(0)));
        assert_eq!(
            c.payload,
            json!({"threadId":"opaque%3Aβ","profileId":"local-advice"})
        );
        assert!(!s.render().contains("private-primary"));
        let active = json!({"missionId":id,"threadId":"opaque%3Aβ","localOnly":true,"attached":true,"enabled":true,
            "conversationId":"mission-advice","generation":11,"pendingCancellation":0,"profileAvailable":true});
        s.data.as_mut().unwrap().missions[0].supervisor = Some(active.clone());
        assert!(s.private_binding().is_none());
        assert!(s
            .command("p".into(), "supervisor.ask", "Not a provider")
            .is_err());
        let c = s.command("d".into(), "supervisor.disable", "").unwrap();
        assert_eq!(c.mission_id.as_ref(), Some(&id));
        assert_eq!((c.expected_revision, c.generation), (Some(12), Some(11)));
        assert_eq!(c.payload, json!({"threadId":"opaque%3Aβ"}));
        assert_eq!(
            s.command("s".into(), "stop", "").unwrap().generation,
            Some(4)
        );
        for (key, value) in [
            ("missionId", json!("other")),
            ("threadId", json!("primary")),
            ("localOnly", json!(false)),
        ] {
            let mut wrong = active.clone();
            wrong[key] = value;
            s.data.as_mut().unwrap().missions[0].supervisor = Some(wrong);
            assert!(s.command("d".into(), "supervisor.disable", "").is_err());
            assert!(!s.render().contains("mission-advice"));
            assert!(!s.render().contains("private-primary"));
        }
        let mut next = s.data.clone().unwrap();
        next.missions[0].id = "new".into();
        next.revision += 1;
        assert!(s.receive(next));
        assert!(s.advisor_panel().is_none());
        assert!(s.command("d".into(), "supervisor.disable", "").is_err());
    }

    fn filter_task(id: &str, status: &str) -> TaskRow {
        TaskRow {
            id: id.into(),
            title: "Same objective".into(),
            status: status.into(),
            ..Default::default()
        }
    }

    fn task_filter_view() -> Session {
        let mut s = Session::default();
        s.inspect = true;
        assert!(s.receive(Workspace {
            project_id: "filter-fixture".into(),
            revision: 1,
            missions: vec![
                MissionRow {
                    id: "mission-a".into(),
                    lead: "lead".into(),
                    objective: "First".into(),
                    generation: 1,
                    tasks: vec![
                        filter_task("task-one", "pending"),
                        TaskRow {
                            owner: Some("engineer".into()),
                            worktree: Some("worktree-a".into()),
                            review_rounds: Some(1),
                            candidate: Some("a".repeat(40)),
                            reviews: vec![dreaming_ui_contract::ReviewRow {
                                round: 1,
                                reviewer: "reviewer-a".into(),
                                decision: "pass".into(),
                                accepted: true,
                                ..Default::default()
                            }],
                            ..filter_task("task-two", "accepted")
                        },
                        TaskRow {
                            owner: Some("engineer-b".into()),
                            worktree: Some("worktree-b".into()),
                            review_rounds: Some(0),
                            ..filter_task("task-three", "running")
                        },
                    ],
                    ..Default::default()
                },
                MissionRow {
                    id: "mission-b".into(),
                    objective: "Second".into(),
                    generation: 1,
                    tasks: vec![filter_task("other-task", "waiting")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }));
        s
    }

    fn choose_reported(s: &mut Session, scope: &TaskFilterScope, status: &str) -> bool {
        s.select_task_status(scope, &TaskStatusChoice::ReportedStatus(status.into()).value())
    }

    #[test]
    fn task_filter_choices_keep_all_reported_statuses_exact_and_separate() {
        let statuses = [
            "stopped", "pending", "running", "waiting", "handback", "reviewing",
            "review_paused", "revision_required", "reviewed", "blocked", "accepted",
            "Future_X", "future_x", "all", "", "<future&>", "future\r\n", "future\n", "future\0",
        ];
        let mut s = task_filter_view();
        let mission = &mut s.data.as_mut().unwrap().missions[0];
        mission.tasks = statuses.iter().enumerate()
            .map(|(i, status)| filter_task(&format!("fixture-{i}"), status))
            .collect();
        let mission = s.mission().unwrap();
        assert_eq!(TaskStatusChoice::All.count(mission), statuses.len());
        let options = TaskStatusChoice::options(mission, &TaskStatusChoice::All);
        assert_eq!(options.len(), statuses.len() + 1);
        assert_eq!(options[0], TaskStatusChoice::All);
        for (i, status) in TASK_STATUS_ORDER.iter().enumerate() {
            assert_eq!(options[i + 1], TaskStatusChoice::ReportedStatus((*status).into()));
            assert_eq!(options[i + 1].label(), *status);
        }
        for status in statuses {
            let choice = TaskStatusChoice::ReportedStatus(status.into());
            assert!(options.contains(&choice));
            assert_eq!(choice.count(mission), 1);
        }
        let keys: std::collections::BTreeSet<_> = options.iter().map(TaskStatusChoice::value).collect();
        assert_eq!(keys.len(), options.len());
        assert!(keys.contains("all") && keys.contains("reported:616c6c") && keys.contains("reported:"));
        assert!(keys.contains("reported:6675747572650d0a"));
        assert!(keys.contains("reported:6675747572650a"));
        assert!(keys.contains("reported:66757475726500"));
        assert_eq!(TaskStatusChoice::ReportedStatus("".into()).label(), "Unspecified");
        let markup = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(markup.contains("Reported status: Future_X"));
        assert!(markup.contains("Reported status: future_x"));
        assert!(markup.contains("Reported status: &lt;future&amp;&gt;"));
        assert!(!markup.contains("<future&>"));
    }

    #[test]
    fn task_filter_selected_mission_rows_and_empty_states_are_presentation_only() {
        let mut s = task_filter_view();
        let scope = s.task_filter_scope().unwrap();
        let before = s.data.clone();
        let main_before = view::conversation(&s, s.data.as_ref().unwrap()).into_string();
        let all_before = view::task_status_filter_results(s.mission().unwrap(), &TaskStatusChoice::All)
            .into_string();
        assert_eq!(all_before.matches("<article>").count(), 3);
        assert!(all_before.find("task-one").unwrap() < all_before.find("task-two").unwrap());
        assert!(all_before.find("task-two").unwrap() < all_before.find("task-three").unwrap());
        assert_eq!(view::task_status_filter_count(s.mission().unwrap(), &TaskStatusChoice::All),
            "Showing 3 of 3 tasks");
        assert!(choose_reported(&mut s, &scope, "accepted"));
        let choice = s.task_status_choice();
        let one = view::task_status_filter_results(s.mission().unwrap(), &choice).into_string();
        let original = all_before.split("<article>").find(|row| row.contains("task-two")).unwrap();
        assert_eq!(one, format!("<article>{original}"));
        let panel = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(panel.contains(r#"id="mission-task-status-filter""#));
        assert!(panel.contains(r#"for="mission-task-status-filter""#));
        assert!(panel.contains("Showing 1 of 3 tasks"));
        assert!(panel.contains("Lead accepted") && panel.contains("worktree-a"));
        assert!(!one.contains("task-one") && !one.contains("task-three"));
        assert!(!one.contains("data-action"));
        assert_eq!(s.data, before);
        assert_eq!(view::conversation(&s, s.data.as_ref().unwrap()).into_string(), main_before);

        assert!(s.select_task_status(&scope, "all"));
        assert_eq!(
            view::task_status_filter_results(s.mission().unwrap(), &s.task_status_choice())
                .into_string(),
            all_before
        );

        // Synthetic ordinary reported transitions, not a provider run. The
        // running task hands back, then a different pending task runs later.
        assert!(choose_reported(&mut s, &scope, "running"));
        let choice = s.task_status_choice();
        let mut next = s.data.clone().unwrap();
        next.revision += 1;
        next.missions[0].tasks[2].status = "handback".into();
        next.missions[0].tasks[2].candidate = Some("b".repeat(40));
        let token = s.task_filter_token();
        assert!(s.receive(next));
        assert_eq!(s.task_filter_token(), token);
        assert_eq!(s.task_status_choice(), choice);
        assert!(TaskStatusChoice::options(s.mission().unwrap(), &choice).contains(&choice));
        let markup = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(markup.contains("Showing 0 of 3 tasks") && markup.contains("No tasks match this status."));
        assert!(!markup.contains("No tasks assigned."));
        let mut next = s.data.clone().unwrap();
        next.revision += 1;
        next.missions[0].tasks[0].status = "running".into();
        next.missions[0].tasks[0].owner = Some("engineer-c".into());
        next.missions[0].tasks[0].worktree = Some("worktree-c".into());
        next.missions[0].tasks[0].review_rounds = Some(0);
        assert!(s.receive(next));
        assert_eq!(s.task_status_choice(), choice);
        assert_eq!(choice.count(s.mission().unwrap()), 1);
        let running = view::task_status_filter_results(s.mission().unwrap(), &choice).into_string();
        assert!(running.contains("task-one") && !running.contains("task-three"));
        let current_all = view::task_status_filter_results(s.mission().unwrap(), &TaskStatusChoice::All).into_string();
        assert!(s.select_task_status(&scope, "all"));
        assert_eq!(
            view::task_status_filter_results(s.mission().unwrap(), &s.task_status_choice())
                .into_string(),
            current_all
        );

        let mut empty = s.data.clone().unwrap();
        empty.revision += 1;
        empty.missions.push(MissionRow {
            id: "mission-empty".into(),
            status: "planning".into(),
            generation: 1,
            ..Default::default()
        });
        assert!(s.receive(empty));
        s.selected = Some("mission-empty".into());
        s.sync_task_status_filter();
        let markup = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(markup.contains("Showing 0 of 0 tasks") && markup.contains("No tasks assigned."));
        assert!(!markup.contains("No tasks match this status."));
        s.selected = None;
        s.sync_task_status_filter();
        let no_mission = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(no_mission.contains("<h2>Tasks</h2>"));
        assert!(!no_mission.contains("mission-task-status-filter"));
    }

    #[test]
    fn task_filter_does_not_mount_without_a_live_scope_after_draft_readback() {
        let mut s = task_filter_view();
        let scope = s.task_filter_scope().unwrap();
        assert!(s.task_filter_token().is_some());
        let all_before = view::task_status_filter_results(s.mission().unwrap(), &TaskStatusChoice::All)
            .into_string();
        let mounted = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        let (_, team) = mounted.split_once(r#"<section class="mission-thread">"#).unwrap();
        let (heading_and_lead, _) = team.split_once("</article>").unwrap();
        assert!(heading_and_lead.contains("<h2>Team and worktrees</h2><article><strong>Lead</strong>"));
        assert!(mounted.contains(r#"id="mission-task-status-filter""#));
        assert!(mounted.contains("Showing 3 of 3 tasks"));
        assert!(choose_reported(&mut s, &scope, "accepted"));

        // New draft retains the wide Details panel, but an accepted readback
        // can fall back to an existing Mission while the draft stays active.
        s.drafting = true;
        s.selected = None;
        s.chat.open = false;
        s.sync_task_status_filter();
        let mut next = s.data.clone().unwrap();
        next.revision += 1;
        assert!(s.receive(next));
        assert!(s.inspect && s.drafting);
        assert_eq!(s.mission().unwrap().id, "mission-a");
        assert!(s.task_filter_scope().is_none() && s.task_filter_token().is_none());
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        let draft = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(!draft.contains("mission-task-status-filter"));
        assert!(!draft.contains("mission-task-filter-count"));
        assert!(!draft.contains("mission-task-filter-results"));
        assert!(!draft.contains("Showing 3 of 3 tasks"));
        let original = format!(
            r#"<section class="mission-thread">{heading_and_lead}</article>{all_before}</section>"#
        );
        assert_eq!(draft.matches(original.as_str()).count(), 1);
        assert_eq!(original.matches("<article>").count(), 4);

        s.selected = None;
        s.sync_task_status_filter();
        let fallback = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert!(fallback.contains("<h2>Tasks</h2>"));
        assert!(!fallback.contains("mission-task-status-filter"));
        assert!(!fallback.contains("mission-task-filter-count"));
        assert!(!fallback.contains("mission-task-filter-results"));
    }

    #[test]
    fn task_filter_keeps_last_confirmed_prerequisites_of_visible_pending_task() {
        let mut s = Session::default();
        s.inspect = true;
        assert!(s.receive(Workspace {
            project_id: "prerequisite-filter-fixture".into(),
            revision: 12,
            missions: vec![MissionRow {
                id: "mission".into(),
                lead: "fixture-lead".into(),
                objective: "Fixture".into(),
                status: "running".into(),
                generation: 1,
                tasks: vec![
                    TaskRow {
                        id: "z/<β>&".into(),
                        title: "Reviewed predecessor".into(),
                        status: "reviewed".into(),
                        ..Default::default()
                    },
                    // Defensive reported snapshot only: an accepted status with
                    // no candidate is not proof of a valid lifecycle transition.
                    TaskRow {
                        id: "accepted-no-artifact".into(),
                        title: "Accepted predecessor".into(),
                        status: "accepted".into(),
                        ..Default::default()
                    },
                    TaskRow {
                        id: "dependent".into(),
                        title: "Pending dependent".into(),
                        status: "pending".into(),
                        waiting_on_prerequisites: vec![
                            "z/<β>&".into(),
                            "UNKNOWN_ID".into(),
                            "dependent".into(),
                            "accepted-no-artifact".into(),
                        ],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        }));
        let scope = s.task_filter_scope().unwrap();
        assert!(s.task_filter_token().is_some());
        let data_before = s.data.clone();
        let main_before = view::conversation(&s, s.data.as_ref().unwrap()).into_string();
        let panel_before = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        let all_before = view::task_status_filter_results(s.mission().unwrap(), &TaskStatusChoice::All)
            .into_string();
        let expected = concat!(
            "Last confirmed: waiting on prerequisite tasks: ",
            r#"<bdi dir="auto">z/&lt;β&gt;&amp;</bdi>, "#,
            r#"<bdi dir="auto">accepted-no-artifact</bdi></p>"#,
        );
        assert_eq!(all_before.matches("<article>").count(), 3);
        assert_eq!(all_before.matches(expected).count(), 1);
        assert!(all_before.contains("Task ID: <code><bdi>z/&lt;β&gt;&amp;</bdi></code>"));
        assert!(all_before.contains("Task ID: <code><bdi>accepted-no-artifact</bdi></code>"));
        assert_eq!(main_before.matches(expected).count(), 1);
        assert_eq!(panel_before.matches(expected).count(), 1);
        assert!(panel_before.contains("Showing 3 of 3 tasks"));
        let (_, team) = panel_before.split_once(r#"<section class="mission-thread">"#).unwrap();
        let (heading_and_lead, _) = team.split_once("</article>").unwrap();
        let original_lead = format!(r#"<section class="mission-thread">{heading_and_lead}</article>"#);
        assert!(original_lead.contains("<article><strong>Lead</strong><code>fixture-lead</code>"));

        assert!(choose_reported(&mut s, &scope, "pending"));
        let choice = s.task_status_choice();
        assert_eq!(choice, TaskStatusChoice::ReportedStatus("pending".into()));
        let pending = view::task_status_filter_results(s.mission().unwrap(), &choice).into_string();
        let panel = view::panel_content(&s, s.data.as_ref().unwrap()).into_string();
        assert_eq!(pending.matches("<article>").count(), 1);
        // The known predecessor IDs remain in this exact historical label,
        // not as separate Task articles; neither unknown nor self appears in it.
        assert_eq!(pending.matches(expected).count(), 1);
        assert_eq!(pending.matches("Last confirmed: waiting on prerequisite tasks:").count(), 1);
        assert!(!pending.contains("UNKNOWN_ID"));
        assert!(!pending.contains(r#"<bdi dir="auto">dependent</bdi>"#));
        assert!(pending.contains("Task ID: <code><bdi>dependent</bdi></code>"));
        assert!(!pending.contains("Task ID: <code><bdi>z/&lt;β&gt;&amp;</bdi></code>"));
        assert!(!pending.contains("Task ID: <code><bdi>accepted-no-artifact</bdi></code>"));
        assert!(!pending.contains("Reviewed predecessor") && !pending.contains("Accepted predecessor"));
        assert!(!pending.contains("data-action"));
        assert_eq!(panel.matches(expected).count(), 1);
        assert!(panel.contains("Showing 1 of 3 tasks"));
        assert!(panel.contains(pending.as_str()) && panel.contains(original_lead.as_str()));
        assert!(!panel.contains("Task ID: <code><bdi>z/&lt;β&gt;&amp;</bdi></code>"));
        assert!(!panel.contains("Task ID: <code><bdi>accepted-no-artifact</bdi></code>"));
        assert_eq!(s.data, data_before);
        assert_eq!(view::conversation(&s, s.data.as_ref().unwrap()).into_string(), main_before);

        assert!(s.select_task_status(&scope, "all"));
        assert_eq!(
            view::task_status_filter_results(s.mission().unwrap(), &s.task_status_choice()).into_string(),
            all_before
        );
        assert_eq!(view::panel_content(&s, s.data.as_ref().unwrap()).into_string(), panel_before);
        assert_eq!(s.data, data_before);
    }

    #[test]
    fn task_filter_resets_context_but_not_a_rejected_readback() {
        let mut s = task_filter_view();
        let scope = s.task_filter_scope().unwrap();
        let token = s.task_filter_token();
        assert!(choose_reported(&mut s, &scope, "accepted"));
        let selected = s.task_status_choice();

        let mut stale = s.data.clone().unwrap();
        stale.revision = 0;
        assert!(!s.receive(stale));
        assert_eq!(s.task_status_choice(), selected);
        let mut foreign = s.data.clone().unwrap();
        foreign.project_id = "other-project".into();
        assert!(!s.receive(foreign.clone()));
        assert_eq!(s.task_status_choice(), selected);
        assert_eq!(s.task_filter_token(), token);

        s.selected = Some("mission-b".into());
        s.sync_task_status_filter();
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        assert!(!choose_reported(&mut s, &scope, "accepted"));
        s.selected = Some("mission-a".into());
        s.sync_task_status_filter();
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);

        for mode in [Panel::Profiles, Panel::Supervisor, Panel::Router] {
            assert!(choose_reported(&mut s, &scope, "accepted"));
            s.panel = mode;
            s.sync_task_status_filter();
            assert!(s.task_filter_token().is_none());
            s.panel = Panel::Tasks;
            s.sync_task_status_filter();
            assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        }
        assert!(choose_reported(&mut s, &scope, "accepted"));
        s.inspect = false;
        s.sync_task_status_filter();
        assert!(s.task_filter_token().is_none());
        s.inspect = true;
        s.sync_task_status_filter();
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);

        assert!(choose_reported(&mut s, &scope, "accepted"));
        s.chat.open = true;
        s.sync_task_status_filter();
        s.chat.open = false;
        s.sync_task_status_filter();
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        assert!(choose_reported(&mut s, &scope, "accepted"));
        s.drafting = true;
        s.sync_task_status_filter();
        s.drafting = false;
        s.sync_task_status_filter();
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);

        assert!(choose_reported(&mut s, &scope, "accepted"));
        let mut generation = s.data.clone().unwrap();
        generation.revision += 1;
        generation.missions[0].generation += 1;
        assert!(s.receive(generation));
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        assert!(!choose_reported(&mut s, &scope, "accepted"));
        let scope = s.task_filter_scope().unwrap();
        assert!(choose_reported(&mut s, &scope, "accepted"));
        let mut fallback = s.data.clone().unwrap();
        fallback.revision += 1;
        fallback.missions.remove(0);
        assert!(s.receive(fallback));
        assert_eq!(s.mission().unwrap().id, "mission-b");
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        let scope = s.task_filter_scope().unwrap();
        assert!(choose_reported(&mut s, &scope, "waiting"));
        s.deny_access("refresh", 401);
        assert!(s.task_filter_token().is_none());
        s.inspect = true;
        assert!(s.receive(foreign));
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
        // Explicit pairing uses a previously unpaired presentation.
        let scope = s.task_filter_scope().unwrap();
        assert!(choose_reported(&mut s, &scope, "accepted"));
        s.paired = false;
        let paired = s.data.clone().unwrap();
        assert!(s.receive(paired));
        assert_eq!(s.task_status_choice(), TaskStatusChoice::All);
    }

    fn native_budget_state() -> Session {
        let mut s = state();
        s.selected = None;
        s.drafting = true;
        let w = s.data.as_mut().unwrap();
        w.mission_budget_v1 = true;
        w.profiles[0].eligibility = Some(dreaming_ui_contract::Eligibility {
            can_start: true,
            reason: "native_ready".into(),
            runtime: "codex".into(),
            ..Default::default()
        });
        s
    }

    #[test]
    fn mission_budget_off_is_exact_legacy_and_apply_is_exact_native_v1_payload() {
        let mut s = native_budget_state();
        let objective = "  Đổi tệp β🦀\n";
        let legacy = json!({"objective":objective,"profileId":"lead@1","profileVersion":9});
        let off = s.command("r".into(), "start", objective).unwrap();
        assert_eq!(off.payload, legacy);
        assert!(s.budget_visible() && s.start_submit_ready());
        assert_eq!(s.budget_summary(), "Mission budget · Off");
        assert!(s.mission_budget.edit("mission-budget-time", "60000"));
        assert!(s.mission_budget.edit("mission-budget-turns", "3"));
        assert!(s.mission_budget.edit("mission-budget-depth", "1"));
        assert_eq!(s.command("r".into(), "start", objective).err(), Some(BUDGET_PENDING));
        assert!(!s.start_submit_ready());
        assert!(s.apply_budget());
        let mut expected = legacy.clone();
        expected["budget"] = json!({"version":1,"maxElapsedMs":60000,"maxTurns":3,"maxDepth":1});
        let on = s.command("r".into(), "start", objective).unwrap();
        assert_eq!(on.payload, expected);
        assert_eq!(on.project_id, "p%3A1");
        assert_eq!(on.expected_revision, Some(12));
        assert!(on.mission_id.is_none() && on.generation.is_none());
        assert!(on.payload["budget"].get("parallelMissions").is_none());
        assert!(on.payload["budget"].get("cost").is_none());
        assert!(s.start_submit_ready());
        s.mission_budget = MissionBudgetDraft::default();
        assert_eq!(s.command("r".into(), "start", objective).unwrap().payload, legacy);
    }

    #[test]
    fn mission_budget_requires_explicit_reapply_after_invalid_changed_or_stale_scope() {
        let mut s = native_budget_state();
        assert!(s.apply_budget());
        for (field, bad) in [
            ("mission-budget-time", "060000"), ("mission-budget-time", "4294967296"),
            ("mission-budget-turns", "0"), ("mission-budget-turns", "3.0"),
            ("mission-budget-depth", "33"), ("mission-budget-depth", " 1"),
        ] {
            assert!(!s.mission_budget.edit(field, bad));
            assert!(!s.apply_budget());
            assert_eq!(s.command("r".into(), "start", "Goal").err(), Some(BUDGET_INVALID));
            assert!(s.mission_budget.dirty() && s.budget_visible());
        }
        assert!(s.mission_budget.edit("mission-budget-time", "60000"));
        assert!(s.apply_budget());
        let original = s.mission_budget.clone();
        assert!(s.hint("p%3A1", "13", "13"));
        assert!(!s.start_submit_ready() && !s.budget_can_apply());
        let mut fresh = s.data.clone().unwrap();
        fresh.revision = 13;
        assert!(s.receive(fresh));
        assert!(s.mission_budget.same_intent(&original));
        assert_eq!(s.command("r".into(), "start", "Goal").err(), Some(BUDGET_PENDING));
        assert!(s.budget_can_apply() && s.apply_budget());
        let mut replacement = s.data.clone().unwrap();
        replacement.revision += 1;
        replacement.profiles[0].version += 1;
        assert!(s.receive(replacement));
        assert!(!s.start_submit_ready());
        assert_eq!(s.command("r".into(), "start", "Goal").err(), Some(BUDGET_PENDING));
        assert!(s.apply_budget());

        // Same displayed profile ID with ambiguous authoritative rows is
        // not sufficient for the owner to attach a budget.
        let mut ambiguous = s.data.clone().unwrap();
        ambiguous.profiles.push(ambiguous.profiles[0].clone());
        assert!(s.receive(ambiguous));
        assert!(!s.budget_can_apply() && !s.apply_budget() && !s.start_submit_ready());
        let mut clean = s.data.clone().unwrap();
        clean.profiles.pop();
        assert!(s.receive(clean));
        assert!(s.budget_can_apply());
        assert!(!s.start_submit_ready(), "a restored binding cannot silently re-arm");
        assert!(s.apply_budget());

        let mut unsupported = s.data.clone().unwrap();
        unsupported.mission_budget_v1 = false;
        assert!(s.receive(unsupported));
        assert!(s.budget_visible() && !s.budget_can_apply() && !s.start_submit_ready());
        assert_eq!(s.command("r".into(), "start", "Goal").err(), Some(BUDGET_PENDING));
        let mut planning_only = s.data.clone().unwrap();
        planning_only.profiles[0].eligibility = Some(planning());
        assert!(s.receive(planning_only));
        assert!(s.budget_visible() && !s.apply_budget());
        assert_eq!(s.command("r".into(), "start", "Goal").err(), Some(BUDGET_PENDING));
        s.mission_budget = MissionBudgetDraft::default();
        assert!(!s.budget_visible() && s.start_submit_ready());
        assert!(s.command("r".into(), "start", "Goal").unwrap().payload.get("budget").is_none());
    }

    #[test]
    fn mission_budget_access_boundary_retires_intent_but_unknown_same_scope_preserves_it() {
        let mut s = native_budget_state();
        assert!(s.apply_budget());
        let before = s.mission_budget.clone();
        let fresh = s.data.clone().unwrap();
        let mut foreign = fresh.clone();
        foreign.project_id = "new-project".into();
        assert!(!s.receive(foreign));
        assert!(s.mission_budget.same_intent(&before));
        assert!(!s.start_submit_ready());
        assert!(s.receive(fresh.clone()));
        assert!(!s.start_submit_ready());
        assert!(s.apply_budget());
        s.deny_access("start", 403);
        assert!(s.paired && s.mission_budget.dirty());
        assert!(!s.start_submit_ready(), "retained access denial cannot re-arm limits");
        s.deny_access("refresh", 401);
        assert!(!s.paired && !s.mission_budget.dirty());
        assert!(s.receive(fresh));
        assert!(!s.mission_budget.dirty());
        assert!(s.command("r".into(), "start", "Goal").unwrap().payload.get("budget").is_none());
    }

    #[test]
    fn mission_budget_acceptance_checks_exact_existing_transaction_and_combined_intent() {
        let mut s = native_budget_state();
        s.data.as_mut().unwrap().missions.push(MissionRow { id:"older".into(), ..Default::default() });
        assert!(s.apply_budget());
        let submitted = s.mission_budget.clone();
        let prior = s.data.clone().unwrap();
        let objective = "Exact β\n  ";
        let new = MissionRow {
            id: "distinct-new".into(), objective: objective.into(),
            execution: Some(Default::default()),
            lead_profile: Some(dreaming_ui_contract::RunProfileView {
                profile_id: "lead@1".into(), profile_version: 9,
                runtime: "codex".into(), current: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut after = prior.clone();
        after.revision += 1;
        after.missions.insert(0, new);
        assert_eq!(submitted.accepted_start(&prior, &after, objective).as_deref(), Some("distinct-new"));
        // Negative shapes: each loses a different exact accepted witness.
        for i in 0..11 {
            let mut bad = after.clone();
            match i {
                0 => bad.project_id = "foreign".into(),
                1 => bad.revision += 1,
                2 => bad.missions[0].id = prior.missions[0].id.clone(),
                3 => bad.missions.swap(1, 2),
                4 => { bad.missions.pop(); },
                5 => bad.missions[0].objective = objective.trim().into(),
                6 => bad.missions[0].lead_profile.as_mut().unwrap().profile_version += 1,
                7 => bad.missions[0].lead_profile.as_mut().unwrap().runtime = "planning".into(),
                8 => bad.missions[0].execution = None,
                9 => bad.mission_budget_v1 = false,
                _ => bad.missions[0].lead_profile.as_mut().unwrap().current = false,
            }
            assert!(submitted.accepted_start(&prior, &bad, objective).is_none(), "{i}");
        }
        assert!(submitted.accepted_start(&prior, &after, "different draft").is_none());
        // Automatic revision change does not pretend to be an owner edit;
        // actual edits or explicit Off cannot be consumed by the old reply.
        assert!(s.receive(after));
        assert!(s.mission_budget.same_intent(&submitted));
        assert!(!s.start_submit_ready());
        assert!(s.mission_budget.edit("mission-budget-depth", "1"));
        assert!(!s.mission_budget.same_intent(&submitted));
        s.mission_budget = MissionBudgetDraft::default();
        assert!(!s.mission_budget.same_intent(&submitted));
    }

    #[test]
    fn mission_budget_controls_are_siblings_of_start_and_share_existing_start_dispatch() {
        let mut s = native_budget_state();
        let w = s.data.as_ref().unwrap();
        let markup = view::conversation(&s, w).into_string();
        let start = markup.find("data-action=\"start\"").unwrap();
        let end = start + markup[start..].find("</form>").unwrap();
        let slot = markup.find("id=\"mission-budget-slot\"").unwrap();
        assert!(end < slot);
        assert!(!markup[start..end].contains("mission-budget-time"));
        let panel = view::mission_budget_panel(&s).into_string();
        assert!(panel.contains("Mission budget · Off") && panel.contains("Role-turn allowance"));
        for id in ["mission-budget-time","mission-budget-turns","mission-budget-depth",
                   "mission-budget-apply","mission-budget-off"] {
            assert!(panel.contains(&format!("id=\"{id}\"")));
        }
        assert_eq!(panel.matches("type=\"button\"").count(), 2);
        assert!(!panel.contains("<form") && !panel.contains("type=\"submit\""));
        assert!(s.mission_budget.edit("mission-budget-time", "60000"));
        let pending = view::mission_budget_panel(&s).into_string();
        assert!(pending.contains("Mission budget · Pending") && !s.start_submit_ready());
        assert!(s.apply_budget());
        assert!(view::mission_budget_panel(&s).into_string().contains("Applied to next Start"));
        s.data.as_mut().unwrap().mission_budget_v1 = false;
        s.invalidate_budget_if_needed();
        assert!(view::mission_budget_panel(&s).into_string().contains("Mission budget · Pending"));
        s.mission_budget = MissionBudgetDraft::default();
        assert!(view::mission_budget_panel(&s).into_string().is_empty());

        // Static source contract only, not an executed native browser or
        // physical key/IME oracle. The old objective shortcut and submit
        // still converge on the ordinary command dispatcher.
        let browser = include_str!("browser.rs");
        let shortcut = include_str!("browser/composer_input.rs");
        assert!(shortcut.contains("(\"objective\", Some(\"start\")) => Some(\"start\")"));
        assert!(browser.contains("budget_action(&button, &name, ev.is_trusted())"));
        assert!(browser.contains("budget_change(&target, ev.is_trusted())"));
        assert!(browser.contains("budget_start_witness()"));
        assert!(browser.contains("let command = SESSION.with_borrow(|s| s.command("));
        let rebind = include_str!("browser/rebind.rs");
        assert!(rebind.matches("s.mission_budget.dirty()").count() >= 2);
        let draft = include_str!("browser/mission_draft.rs");
        assert!(draft.contains("s.mission_budget.same_intent(&sent.budget)"));
        assert!(draft.contains("sent.objective"));
    }

    #[test]
    fn mission_budget_retained_nonstart_denial_requires_explicit_reapply() {
        let mut s = native_budget_state();
        assert!(s.apply_budget());
        let submitted = s.mission_budget.clone();
        let fresh = s.data.clone().unwrap();
        s.deny_access("profile.preflight", 403);
        assert!(s.paired && s.data.as_ref() == Some(&fresh));
        assert!(s.mission_budget.dirty() && s.mission_budget.same_intent(&submitted));
        assert!(s.mission_budget.needs_reapply);
        assert_eq!(s.budget_summary(), "Mission budget · Pending");
        assert!(!s.start_submit_ready());
        assert_eq!(s.command("r".into(), "start", "Goal").err(), Some(BUDGET_PENDING));
        assert!(s.receive(fresh));
        assert!(s.mission_budget.dirty() && !s.start_submit_ready());
        assert!(s.apply_budget() && s.start_submit_ready());
        assert!(s.command("r".into(), "start", "Goal").unwrap().payload.get("budget").is_some());

        // Off is still the original unrestricted-by-optional-budget shape.
        let mut off = native_budget_state();
        let legacy = off.command("r".into(), "start", "Goal").unwrap();
        off.deny_access("profile.preflight", 403);
        assert!(off.paired && !off.mission_budget.dirty());
        assert_eq!(off.command("r".into(), "start", "Goal").unwrap(), legacy);
    }

    #[test]
    fn mission_budget_unconfirmed_start_demotes_both_readback_witnesses_before_publication() {
        // Static source ordering only. Do not give a returned but unconfirmed
        // limited Start a fresh presentation witness for either consumer.
        let browser = include_str!("browser.rs");
        let reply = browser.split_once("if s.receive(snapshot) {").unwrap().1;
        let role = reply.find("role_workspace_accepted = !uncertain;").unwrap();
        let handoff = reply.find("handoff_fresh = !uncertain;").unwrap();
        let demote = reply.find("if budget_unconfirmed {").unwrap();
        let role_false = reply.find("role_workspace_accepted = false;").unwrap();
        let handoff_false = reply.find("handoff_fresh = false;").unwrap();
        let retired = reply.find("s.mission_budget.invalidate();").unwrap();
        let role_publish = reply.find("if role_workspace_accepted { relay_dom::role_workspace_read(role_read_stamp); }").unwrap();
        let handoff_publish = reply.find("if handoff_fresh {").unwrap();
        assert!(role < handoff && handoff < demote && demote < role_false
            && role_false < handoff_false && handoff_false < retired
            && retired < role_publish && retired < handoff_publish);
        let conditional = &reply[demote..retired];
        assert!(conditional.contains("role_workspace_accepted = false;"));
        assert!(conditional.contains("handoff_fresh = false;"));
        assert!(!reply[role..demote].contains("role_workspace_read("));
        assert!(!reply[handoff..demote].contains("mission_handoff::enable_closed("));
        assert!(!reply[demote..role_publish].contains("role_workspace_accepted = true;"));
        assert!(!reply[demote..handoff_publish].contains("handoff_fresh = true;"));
    }

    #[test]
    fn mission_objective_uses_exact_raw_utf8_byte_boundary_and_payload() {
        let s = state();
        let before = s.data.clone();
        for text in [
            "a".repeat(4096),
            "🦀".repeat(1024),
            format!(" {} ", "β".repeat(2047)),
        ] {
            assert_eq!(text.len(), 4096);
            let command = s.command("request%3Aβ".into(), "start", &text).unwrap();
            assert_eq!(command.request_id, "request%3Aβ");
            assert_eq!(command.action, "start");
            assert_eq!(command.project_id, "p%3A1");
            assert_eq!(command.expected_revision, Some(12));
            assert!(command.mission_id.is_none() && command.generation.is_none());
            assert_eq!(
                command.payload,
                json!({"objective": &text, "profileId": "lead@1", "profileVersion": 9})
            );
            assert_eq!(command.payload["objective"].as_str().unwrap().as_bytes(), text.as_bytes());
            let over = format!("{text} ");
            assert_eq!(over.len(), 4097);
            assert_eq!(
                s.command("request%3Aβ".into(), "start", &over).err(),
                Some("Mission objectives must be at most 4096 UTF-8 bytes. Shorten the objective and try again.")
            );
        }
        assert_eq!(s.data, before);
    }

    #[test]
    fn invalid_mission_objective_keeps_session_and_uses_existing_warning() {
        let mut s = state();
        s.drafting = true;
        s.notice = Some("Existing notice".into());
        let chat_draft = "Unsent β🦀 chat draft";
        let caret = (1, 7, "backward".to_owned());
        s.chat.drafts.insert(None, chat_draft.into());
        s.chat.draft_positions.insert(None, caret.clone());
        let before_data = s.data.clone();
        let before_selection = (s.selected.clone(), s.profile.clone(), s.supervisor_mission.clone());
        let before_flags = (s.paired, s.ready, s.drafting, s.start_stale, s.pending_revision);
        let before_notice = s.notice.clone();
        let over = "a".repeat(4097);
        for (text, expected) in [
            ("", "Describe your objective."),
            (" \n\t\u{2003}", "Describe your objective."),
            ("start\0here", "Mission objectives cannot contain NUL characters."),
            ("\0", "Mission objectives cannot contain NUL characters."),
            (over.as_str(), "Mission objectives must be at most 4096 UTF-8 bytes. Shorten the objective and try again."),
        ] {
            assert_eq!(s.command("r".into(), "start", text).err(), Some(expected));
            assert_eq!(s.data, before_data);
            assert_eq!((s.selected.clone(), s.profile.clone(), s.supervisor_mission.clone()), before_selection);
            assert_eq!((s.paired, s.ready, s.drafting, s.start_stale, s.pending_revision), before_flags);
            assert_eq!(s.notice, before_notice);
            assert_eq!(s.chat.drafts.get(&None).map(String::as_str), Some(chat_draft));
            assert_eq!(s.chat.draft_positions.get(&None), Some(&caret));

            // Mirror the existing browser Err branch without submitting or
            // altering the editing node: the notice is not a Lead warning.
            let mut display = state();
            display.drafting = true;
            display.notice = Some(expected.into());
            assert!(!view::inline_start_alert(&display));
            let warning = view::notice(&display).into_string();
            assert!(warning.contains("role=\"alert\"") && warning.contains(expected));
        }

        let exact = "  Dự án 🦀\r\nkeep these bytes  ";
        let command = s.command("r".into(), "start", exact).unwrap();
        assert_eq!(command.payload["objective"].as_str(), Some(exact));
        assert_eq!(s.data, before_data);
        assert_eq!(s.notice, before_notice);

        // Do not turn objective validation into a different authority path.
        s.start_stale = true;
        assert_eq!(
            s.command("r".into(), "start", "\0").err(),
            Some("Refresh the workspace before starting a mission.")
        );
        s.data.as_mut().unwrap().capabilities.retain(|cap| cap != "start");
        assert_eq!(
            s.command("r".into(), "start", "\0").err(),
            Some("This action is not available in this workspace.")
        );
    }
}
