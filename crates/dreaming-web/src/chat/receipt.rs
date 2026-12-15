//! Interpret the profile pinned to this turn, not the profile in today's
//! editor or the current native grant. Never derive authority from a receipt.
use super::*;

// Use only the recorded capability/resource pairs we can explain. A newer
// contract, partial record or duplicate makes that whole column unknown.
// Don't echo opaque resources or extra metadata, even under Technical details.
const SCOPES: [(&str, &str, &str); 3] = [
    (
        "read",
        "host-readable",
        "Read files your account can access",
    ),
    ("write", "project", "Edit project files"),
    ("shell", "sandbox", "Shell commands under sandbox policy"),
];
fn column(value: &Value) -> Option<[bool; 3]> {
    let mut included = [false; 3];
    for row in value.as_array()?.iter() {
        if row.as_object()?.len() != 2 {
            return None;
        }
        let i = SCOPES.iter().position(|(capability, resource, _)| {
            row["capability"] == *capability && row["resource"] == *resource
        })?;
        if included[i] {
            return None;
        }
        included[i] = true;
    }
    Some(included)
}

fn digest(raw: &str) -> bool {
    let suffix = raw.strip_prefix("sha256:").unwrap_or(raw);
    suffix.len() == 64 && suffix.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

fn label(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .map(approval::visible)
}

pub(super) fn view(chat: &Chat, w: &Workspace, t: &Thread) -> Html {
    let Some(pin) = &t.profile else {
        return html! {};
    };
    let version = pin["version"].as_u64().filter(|&n| n > 0);
    let current = version.and_then(|v| {
        let id = pin["id"].as_str()?;
        let s = chat.snapshot.as_ref()?;
        if s.project_id != w.project_id || id.trim().is_empty() {
            return None;
        }
        let mut matches = w.profiles.iter().filter(|row| row.id == id);
        let row = matches.next()?;
        (matches.next().is_none() && row.version >= v).then_some(row.version)
    });
    let supported = t.provider == "codex"
        && t.mode == "workspace-write"
        && t.supervisor_for.is_none()
        && t.cockpit_pin.is_none();
    let grants =
        ["requested", "effective"].map(|key| supported.then(|| column(&pin[key])).flatten());
    html! {
        details.identities.profile-receipt {
            summary {
                bdi { (label(&pin["name"]).unwrap_or_else(|| "Coding profile".into())) }
                @if let Some(v)=version { " · v" (v) }
                @else { " · Version unknown" }
                @if let Some(saved)=current {
                    @if Some(saved)!=version { " · saved v" (saved) }
                } @else if chat.profile_block(w)==Some(access::Block::Archived) {
                    " · Archived"
                } @else { " · Current version unknown" }
            }
            p { "Policy for this turn, not current access or proof of enforcement." }
            table aria-label="Recorded profile policy" {
                thead { tr { th scope="col" { "Scope" } th scope="col" {"Requested"} th scope="col" {"Effective"} } }
                tbody {
                    @for (i,(_,_,scope)) in SCOPES.iter().enumerate() {
                        tr {
                            th scope="row" { (scope) }
                            @for set in grants {
                                td { @match set {
                                    None => { "Unknown" }
                                    Some(flags) if flags[i] => { "Included" }
                                    _ => { "Not listed" }
                                } }
                            }
                        }
                    }
                }
            }
            p { "Context " @if pin["sent"]==true { "sent to the CLI" } @else { "delivery not confirmed" } }
            @if supported && pin["injection"]=="additional_context" {
                p { "Instructions and skills: request context, not system policy." }
            }
            @if let (Some(loaded),Some(omitted))=(pin["loadedSkills"].as_u64(),pin["omittedOptional"].as_u64()) {
                p { "Skills prepared: " (loaded) " · Optional omitted: " (omitted) }
            }
            details {
                summary { "Technical details" }
                p { "Profile ID " code { (label(&pin["id"]).unwrap_or_else(|| "Unknown".into())) } }
                p { "Manifest digest " code { (pin["manifestDigest"].as_str().filter(|s|digest(s)).unwrap_or("Unknown")) } }
                @for (i,(key,name)) in [("requested","Requested"),("effective","Effective")].iter().enumerate() {
                    p { (name) " grants " code {
                        @if grants[i].is_some() { (pin[*key]) } @else { "Unknown" }
                    } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    fn sample() -> Value {
        let grants = json!([
            {"capability":"read","resource":"host-readable"},
            {"capability":"write","resource":"project"},
            {"capability":"shell","resource":"sandbox"}
        ]);
        json!({"id":"dev","version":2,"name":"Dev <team>","sent":true,
            "loadedSkills":1,"omittedOptional":2,"manifestDigest":format!("sha256:{}", "b".repeat(64)),
            "requested":grants,"effective":grants})
    }

    fn render(pin: Value, project: &str, current: Option<u64>) -> String {
        let c=Chat {
            selected: Some("a".into()),
            snapshot:Some(serde_json::from_value(json!({
                "projectId":"workspace","providers":[], "threads":[{
                    "id":"a","title":"Fixture","turnId":"turn","provider":"codex","mode":"workspace-write",
                    "profile":pin, "status":"failed","stopping":false,"messages":[]
                }]
            })).unwrap()),
            ..Default::default()
        };
        let w = Workspace {
            project_id: project.into(),
            profiles: current
                .into_iter()
                .map(|version| ProfileRow {
                    id: "dev".into(),
                    version,
                    name: "Later name".into(),
                    chat_writable: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(!c.access_valid(&w));
        controls(&c, &w).into_string()
    }

    #[test]
    fn current_and_prior_pins_are_not_live_grants() {
        let html = render(sample(), "workspace", Some(2));
        assert!(html.contains("Dev &lt;team&gt;") && !html.contains("Later name"));
        assert!(html.contains("not current access") && html.contains("sent to the CLI"));
        assert!(
            html.contains("Read files your account can access")
                && html.contains("Edit project files")
        );
        assert!(html.contains("Shell commands under sandbox policy"));
        assert_eq!(html.matches(">Included<").count(), 6);
        assert!(html.contains("Skills prepared: 1") && html.contains("Optional omitted: 2"));
        assert!(html.find("Technical details").unwrap() < html.find("host-readable").unwrap());
        assert!(html.contains(&"b".repeat(64)) && !html.contains("saved v"));
        let old = render(sample(), "workspace", Some(3));
        assert!(old.contains("v2 · saved v3") && !old.contains("Later name"));
        for (project, current) in [
            ("other", Some(3)),
            ("workspace", None),
            ("workspace", Some(1)),
        ] {
            let html = render(sample(), project, current);
            assert!(!html.contains("saved v") && html.contains("Current version unknown"));
        }
    }

    #[test]
    fn distinguish_requested_and_effective_deny_ambiguous_fields() {
        let mut pin = sample();
        pin["effective"] = json!([{"capability":"write","resource":"project"}]);
        pin["sent"] = json!(false);
        let html = render(pin.clone(), "workspace", Some(2));
        assert_eq!(html.matches(">Included<").count(), 4);
        assert_eq!(html.matches(">Not listed<").count(), 2);
        assert!(html.contains("not confirmed"));
        for invalid in [
            json!(null),
            json!("private-payload"),
            json!([{"capability":"read","resource":"private-payload"}]),
            json!([{"capability":"shell","resource":"sandbox","extra":"private-payload"}]),
            json!([{"capability":"write","resource":"project"},{"capability":"write","resource":"project"}]),
        ] {
            pin["effective"] = invalid;
            pin["sent"] = json!("true");
            pin["manifestDigest"] = json!("private-payload");
            pin["context"] = json!("private-payload");
            let html = render(pin.clone(), "workspace", Some(2));
            assert_eq!(html.matches(">Included<").count(), 3);
            assert!(html.matches(">Unknown<").count() >= 3 && !html.contains("private-payload"));
            assert!(!html.contains("sent to the CLI"));
        }
    }

    #[test]
    fn distinguish_recorded_injection_from_an_inference() {
        let mut pin = sample();
        assert!(!render(pin.clone(), "workspace", None).contains("request context"));
        pin["injection"] = json!("private-alternative");
        let html = render(pin.clone(), "workspace", None);
        assert!(!html.contains("request context") && !html.contains("private-alternative"));
        pin["injection"] = json!("additional_context");
        assert!(render(pin, "workspace", None).contains("request context, not system policy"));
    }
}
