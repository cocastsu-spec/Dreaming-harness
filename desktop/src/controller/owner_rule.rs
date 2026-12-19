//! Owner-bound native desktop operations. No transport or renderer command
//! calls these methods. Rendered data supplies a proposed draft, never consent.
pub(crate) mod modal;
use super::Controller;
use crate::local::Desktop;
use dreaming_providers::Provider;
use dreaming_server::embedded::{
    owner_rules::{PreparedOwnerDirect, RuleSnapshot},
    Embedded,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

pub struct Open {
    project: PathBuf,
    host: Weak<Embedded>,
    pub rule: RuleSnapshot,
}
impl Open {
    pub fn project(&self) -> &Path {
        &self.project
    }
    fn current(&self, desktop: &Desktop) -> Option<Arc<Embedded>> {
        let active = desktop.current()?;
        (Weak::ptr_eq(&self.host, &Arc::downgrade(&active))
            && desktop.status_target()?.project() == self.project)
            .then_some(active)
    }
}
pub struct Send {
    pub open: Open,
    pub preview: PreparedOwnerDirect,
    epoch: String,
}
pub enum Edit<'a> {
    Save(&'a str),
    Enabled(bool),
    Forget,
}

// Native EDIT and caption strings must not hide control sequences. Ordinary
// Vietnamese, combining marks and emoji remain untouched. Model IDs are
// displayed literally (no bidi overrides or control characters accepted).
pub fn visible(text: &str) -> bool {
    !text.chars().any(|c| (c.is_control() && !matches!(c, '\t' | '\n')) ||
        matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
struct Input {
    epoch: String,
    provider: Provider,
    model: String,
    effort: Option<String>,
    prompt: String,
}
fn parse(raw: &str) -> Option<Input> {
    if raw.len() > 448 * 1024 {
        return None;
    }
    let [epoch, provider, model, effort, prompt]: [String; 5] = serde_json::from_str(raw).ok()?;
    let digest = epoch.strip_prefix("sha256:")?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || model.is_empty()
        || model.len() > 256
        || model.starts_with('-')
        || model.trim() != model
        || model.eq_ignore_ascii_case("default")
        || model.eq_ignore_ascii_case("unavailable")
        || !visible(&model)
        || model.chars().any(char::is_control)
        || !matches!(
            effort.as_str(),
            "" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
        )
        || prompt.len() > 64 * 1024
        || prompt.trim().is_empty()
        || !visible(&prompt)
    {
        return None;
    }
    Some(Input {
        epoch,
        provider: match provider.as_str() {
            "codex" => Provider::Codex,
            "claude" => Provider::Claude,
            _ => return None,
        },
        model,
        effort: (!effort.is_empty()).then_some(effort),
        prompt,
    })
}
impl Controller {
    pub fn open_rule(&self) -> Option<Open> {
        let guard = self.owner.try_write().ok()?;
        let desktop = guard.as_ref()?;
        let project = desktop.status_target()?.project().to_owned();
        let host = desktop.current()?;
        Some(Open {
            project,
            rule: host.owner_rule().ok()?,
            host: Arc::downgrade(&host),
        })
    }
    pub fn change_rule(&self, open: &Open, edit: Edit<'_>) -> bool {
        let Ok(guard) = self.owner.try_write() else {
            return false;
        };
        let Some(host) = guard.as_ref().and_then(|d| open.current(d)) else {
            return false;
        };
        match edit {
            Edit::Save(text) if visible(text) => host.save_owner_rule(&open.rule, text),
            Edit::Enabled(b) => host.enable_owner_rule(&open.rule, b),
            Edit::Forget => host.forget_owner_rule(&open.rule),
            _ => return false,
        }
        .is_ok()
    }
    pub fn preview_rule(&self, open: Open, raw: &str) -> Option<Send> {
        let d = parse(raw)?;
        if !open.rule.text.as_deref().is_some_and(visible) {
            return None;
        }
        let guard = self.owner.try_write().ok()?;
        let host = open.current(guard.as_ref()?)?;
        let preview = host
            .prepare_owner_composer(
                &open.rule, &d.epoch, d.provider, d.model, d.effort, d.prompt,
            )
            .ok()?;
        Some(Send {
            open,
            preview,
            epoch: d.epoch,
        })
    }
    pub async fn send_rule(&self, send: Send) -> Option<String> {
        // The desktop selection/retirement cannot change across this one
        // admission, even with an intervening reconnect or a modal callback.
        let guard = self.owner.try_write().ok()?;
        let host = send.open.current(guard.as_ref()?)?;
        if !host.current_owner_composer(&send.epoch) {
            return None;
        }
        host.confirm_owner_direct(&send.preview).await.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn draft_capsule_accepts_only_explicit_fresh_read_targets() {
        let epoch = format!("sha256:{}", "b".repeat(64));
        let raw = |p: &str, m: &str, e: &str, d: &str| json!([epoch, p, m, e, d]).to_string();
        let input = parse(&raw("codex", "model-a", "high", "  tiếng Việt\t\n🤖")).unwrap();
        assert_eq!(input.prompt, "  tiếng Việt\t\n🤖");
        assert_eq!(input.effort.as_deref(), Some("high"));
        for sample in [
            raw("cockpit", "m", "", "x"),
            raw("claude", "default", "", "x"),
            raw("claude", "m", "\n", "x"),
            raw("claude", "m", "", "x\u{202e}"),
            raw("claude", "m", "", "\u{0}"),
            raw("claude", "m", "", "   "),
        ] {
            assert!(parse(&sample).is_none());
        }
        assert!(parse(r#"{"model":"x","scope":"trusted"}"#).is_none());
    }

    #[tokio::test]
    async fn native_editor_scopes_revision_and_physical_root() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("A");
        let b = tmp.path().join("B");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let c = Controller::new(tmp.path().join("App"));
        *c.owner.try_write().unwrap() = Some(Desktop::new(&c.root).unwrap());
        assert!(c.open_rule().is_none()); // app-private workspace
        assert!(c.select(Some(a.clone())));
        let empty = c.open_rule().unwrap();
        assert!(c.change_rule(&empty, Edit::Save("Tiếng Việt\n🤖")));
        assert!(!c.change_rule(&empty, Edit::Forget));
        let old = c.open_rule().unwrap();
        assert!(c.select(Some(b)));
        assert!(!c.change_rule(&old, Edit::Enabled(false)));
        assert!(c.select(Some(a.clone())));
        assert!(!c.change_rule(&old, Edit::Forget));
        let current = c.open_rule().unwrap();
        assert_eq!(current.rule.text.as_deref(), Some("Tiếng Việt\n🤖"));
        assert!(c.change_rule(&current, Edit::Enabled(false)));
        assert!(!c.open_rule().unwrap().rule.enabled);
        assert!(c.change_rule(&c.open_rule().unwrap(), Edit::Forget));
        assert!(c.open_rule().unwrap().rule.text.is_none());
    }

    #[tokio::test]
    async fn native_confirmation_fences_cancel_revocation_rebind_and_untrusted_renderer() {
        use dreaming_server::embedded::WINDOW;
        use http::Request;
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("A");
        let b = tmp.path().join("B");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let c = Controller::new(tmp.path().join("App"));
        *c.owner.try_write().unwrap() = Some(Desktop::new(&c.root).unwrap());
        assert!(c.select(Some(a.clone())));
        assert!(c.change_rule(&c.open_rule().unwrap(), Edit::Save("Nguyên văn riêng")));
        let snapshot = || {
            Request::get("dreaming://localhost/api/v1/chat")
                .header("x-dreaming-view", "workspace")
                .body(vec![])
                .unwrap()
        };
        let res = c.dispatch(WINDOW, snapshot()).await;
        let v: serde_json::Value = serde_json::from_slice(res.body()).unwrap();
        let epoch = v["forkDraftEpochV1"].as_str().unwrap();
        let raw = json!([epoch, "codex", "test-model", "high", "  dòng một\\n🤖 "]).to_string();
        let canceled = c.preview_rule(c.open_rule().unwrap(), &raw).unwrap();
        assert_eq!(canceled.preview.draft().prompt, "  dòng một\\n🤖 ");
        assert!(canceled
            .preview
            .provider_input()
            .contains("Nguyên văn riêng"));
        drop(canceled); // opening/closing the dialog must never persist/admit
        assert_eq!(
            v,
            serde_json::from_slice::<serde_json::Value>(
                c.dispatch(WINDOW, snapshot()).await.body()
            )
            .unwrap()
        );
        let disabled = c.preview_rule(c.open_rule().unwrap(), &raw).unwrap();
        assert!(c.change_rule(&c.open_rule().unwrap(), Edit::Enabled(false)));
        assert!(c.send_rule(disabled).await.is_none());
        assert!(c.preview_rule(c.open_rule().unwrap(), &raw).is_none());
        assert!(c.change_rule(&c.open_rule().unwrap(), Edit::Enabled(true)));
        let stale = c.preview_rule(c.open_rule().unwrap(), &raw).unwrap();
        assert!(c.select(Some(b)));
        assert!(c.select(Some(a)));
        assert!(c.send_rule(stale).await.is_none()); // even same path/new host
        assert!(c.preview_rule(c.open_rule().unwrap(), &raw).is_none()); // stale compositor
        let final_v: serde_json::Value =
            serde_json::from_slice(c.dispatch(WINDOW, snapshot()).await.body()).unwrap();
        assert!(final_v["threads"].as_array().unwrap().is_empty());
        assert!(!final_v.to_string().contains("Nguyên văn riêng"));
    }
}
