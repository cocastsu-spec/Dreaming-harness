//! Owner-only controls. Details are fetched on demand and never retained in a workspace.
use super::*;
use crate::view::icon;
use maud::{html, Html};

fn choice(id: &str, values: &[&str], current: &str) -> Html {
    html! { select data-field=(id) {
        @for option in values {
            option selected[*option==current] value=(option) {
                @match *option {
                    "supervised" => { "Supervised · Approve changes" }
                    "ask" => { "Ask · Confirm when required" }
                    "full_access" => { "Full access · Within grants" }
                    _ => { (option) }
                }
            }
        }
    }}
}

/// An owner-requested diagnostic is a hint about one saved version, never
/// proof of a live model, an edit grant, or an instruction to start chat.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn desktop_check(query: &Value, data: &Value, desktop: bool) -> Option<String> {
    #[derive(serde::Deserialize)]
    #[serde(
        tag = "status",
        rename_all = "snake_case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    enum Status {
        Blocked {
            id: String,
            version: u64,
            reason: String,
        },
        Matched {
            id: String,
            version: u64,
            cli_configured: bool,
            loaded_skills: u64,
            omitted_optional: u64,
        },
    }
    if query["projectId"].as_str()? != data["projectId"].as_str()?
        || query["expectedRevision"].as_u64()? != data["revision"].as_u64()?
    {
        return None;
    }
    let matches = |id: &str, version| {
        !id.is_empty() && version > 0 && query["id"] == id && query["profileVersion"] == version
    };
    match serde_json::from_value(data["desktopProfile"].clone()).ok()? {
        Status::Blocked {
            id,
            version,
            reason,
        } if matches(&id, version)
            && !reason.trim().is_empty()
            && reason.len() <= 256
            && !reason.chars().any(char::is_control) =>
        {
            Some(format!(
                "Not available for desktop chat · v{version}. {reason}"
            ))
        }
        Status::Matched {
            id,
            version,
            cli_configured,
            loaded_skills,
            omitted_optional,
        } if matches(&id, version) && loaded_skills.checked_add(omitted_optional)? <= 16 => {
            let mut text = format!("Profile v{version} matches. Skills checked: {loaded_skills}.");
            if omitted_optional != 0 {
                text.push_str(&format!(" Optional skills skipped: {omitted_optional}."));
            }
            text.push_str(if !cli_configured {
                " Local Codex is not configured on this host."
            } else if desktop {
                " Project access, sign-in and model availability were not checked."
            } else {
                " Use the desktop app to edit. Access and sign-in were not checked."
            });
            Some(text)
        }
        _ => None,
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub fn grant(row: &Value) -> Html {
    html! {
        fieldset {
            legend { "Permission" }
            label { "Capability"
                (choice("grant-type",&["read","write","shell","network","tool","browser","context","observe","message"],text(&row["capability"])))
            }
            label { "Resource ID" input required data-field="resource" spellcheck="false" value=(text(&row["resource"])); }
            button type="button" data-action="remove-entry" { "Remove permission" }
        }
    }
}

const DIGEST_HINT: &str = "64 lowercase hex digits, with or without sha256:";

pub fn skill(row: &Value) -> Html {
    html! {
        fieldset {
            legend { "Skill" }
            label { "Skill ID" input required data-field="id" spellcheck="false" value=(text(&row["id"])); }
            label { "Version" input required data-field="version" spellcheck="false" value=(text(&row["version"])); }
            label.digest {
                "SHA-256 digest"
                input required data-field="digest" spellcheck="false" value=(text(&row["digest"]))
                    pattern="(?:sha256:)?[0-9a-f]{64}" title="64 lowercase hex digits, optionally prefixed with sha256:";
                small { (DIGEST_HINT) }
            }
            label.toggle { input type="checkbox" data-field="required" checked[row["required"]==true]; "Required for launch" }
            button type="button" data-action="remove-entry" { "Remove skill" }
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod installed;

// The profile service limits the exact UTF-8 string, not the browser's
// UTF-16 textarea length. Keep this local feedback aligned with that rule;
// the service remains authoritative and validates every saved profile.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn profile_prompt_error(prompt: &str) -> Option<String> {
    if prompt.trim().is_empty() {
        Some("Profile instructions cannot be blank.".into())
    } else if prompt.contains('\0') {
        Some("Profile instructions cannot contain a NUL character.".into())
    } else if prompt.len() > 4000 {
        Some(format!(
            "Profile instructions use {} UTF-8 bytes; the limit is 4,000. Shorten them and try again.",
            prompt.len()
        ))
    } else {
        None
    }
}

fn launch_fields(p: &Value) -> Html {
    let c = choices::Choices::loading(p);
    html! {
        div #launch-options { (editor_view::launch_fields(&c)) }
        (editor_view::fixed_fields(&c))
        section {
            strong { "Permissions" }
            p.meta { "These are requests. The runtime must enforce each resource grant before launch." }
            label { "Permission mode" (choice("profile-mode",&["supervised","ask","full_access"],text(&p["mode"]))) }
            div #grant-items {
                @for g in p["grants"].as_array().into_iter().flatten() { (grant(g)) }
            }
            button #add-grant type="button" data-action="add-grant" aria-controls="grant-items" { "+ Permission" }
        }
        section {
            strong { "Skills" }
            div #skill-source {
                p.meta { "Install each pinned skill under skills/<digest>.md in the server data directory. Use the 64 hex digits as the filename. Missing required skills block launch." }
            }
            div #skill-items {
                @for row in p["skills"].as_array().into_iter().flatten() { (skill(row)) }
            }
            button #add-skill type="button" data-action="add-skill" aria-controls="skill-items" { "+ Skill" }
        }
    }
}

pub fn dialog(action: &str, row: &ProfileRow, p: &Value) -> Html {
    let edit = action == "profile.edit";
    let create = action == "profile.create";
    let archive = action == "profile.archive";
    let title = match action {
        "profile.create" => "New profile",
        "profile.edit" => "Edit profile",
        "profile.duplicate" => "Duplicate profile",
        _ => "Archive profile",
    };
    html! {
        dialog #profile-editor aria-labelledby="editor-title" {
            div.title {
                h2 #editor-title { (title) }
                button type="button" data-action="close-editor" aria-label="Close profile editor" title="Close (Esc)" {
                    (icon("M6 6 18 18M6 18 18 6"))
                }
            }
            form data-action=(action) data-id=(row.id) autocomplete="off" {
                div.editor-body {
                    section {
                        @if !create { small { (row.id) " · v" (row.version) } }
                        @if archive {
                            p { "Archive “" (row.name) "”? Existing runs keep their pinned configuration. New runs cannot select this profile." }
                        } @else {
                            div.profile-grid {
                                @if !edit { label { "New profile ID" input #new-id required autofocus spellcheck="false" maxlength="128"; } }
                                label { "Name" input #profile-name required autofocus[edit] maxlength="140" value=(row.name); }
                                @if create || edit {
                                    label { "Role" (choice("profile-role",&["lead","engineer","reviewer","supervisor"],text(&p["role"]))) }
                                }
                            }
                            @if create || edit {
                                label { "Profile instructions"
                                    textarea #profile-prompt rows="3" required maxlength="4000" aria-describedby="profile-prompt-limit" { "\n" (text(&p["system_prompt"])) }
                                }
                                small.meta #profile-prompt-limit {
                                    "Up to 4,000 UTF-8 bytes. Accented characters and emoji may use more than one byte."
                                }
                                label.toggle { input #profile-supervises type="checkbox" checked[p["supervisor_default"]==true]; "Supervisor by default" }
                            }
                        }
                    }
                    @if create || edit { (launch_fields(p)) }
                }
                div.editor-footer {
                    p #editor-notice role="alert" {}
                    button type="button" data-action="close-editor" autofocus[archive] { "Cancel" }
                    button.primary type="submit" { @if archive {"Archive"} @else {"Save profile"} }
                }
            }
        }
    }
}
impl Session {
    pub fn profile_query(&self, id: &str) -> Result<Value, &'static str> {
        if !self.allowed("profile.detail") {
            return Err("Editor access unavailable.");
        }
        let w = self.data.as_ref().ok_or("Connect first.")?;
        let profile = w
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or("Missing profile.")?;
        Ok(
            json!({"projectId":w.project_id,"id":profile.id,"profileVersion":profile.version,"expectedRevision":w.revision}),
        )
    }

    pub fn profile_command(
        &self,
        request_id: String,
        action: &str,
        id: &str,
        mut fields: Value,
    ) -> Result<Command, &'static str> {
        if !matches!(
            action,
            "profile.create" | "profile.duplicate" | "profile.edit" | "profile.archive"
        ) || !self.allowed(action)
            || !fields.is_object()
        {
            return Err("This action is unavailable.");
        }
        let w = self.data.as_ref().ok_or("Connect first.")?;
        let version = if action == "profile.create" {
            0
        } else {
            w.profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or("Profile is no longer available.")?
                .version
        };
        fields["id"] = json!(id);
        fields["profileVersion"] = json!(version);
        Ok(Command {
            request_id,
            action: action.to_owned(),
            project_id: w.project_id.clone(),
            mission_id: None,
            generation: None,
            expected_revision: Some(w.revision),
            payload: fields,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_prompt_validation_matches_utf8_byte_semantics() {
        for valid in [
            "a".repeat(4000),
            "ế".repeat(1333) + "a",
            "🦀".repeat(1000),
            "Ghi chú đ\r\nTiếp tục".into(),
        ] {
            assert_eq!(profile_prompt_error(&valid), None);
        }
        assert!(profile_prompt_error(&"a".repeat(4001))
            .unwrap()
            .contains("4001 UTF-8 bytes"));
        assert!(profile_prompt_error(&"ế".repeat(1334))
            .unwrap()
            .contains("4002 UTF-8 bytes"));
        assert!(profile_prompt_error(&"🦀".repeat(1001))
            .unwrap()
            .contains("4004 UTF-8 bytes"));
        assert!(profile_prompt_error(" \t\n").unwrap().contains("blank"));
        assert!(profile_prompt_error("").unwrap().contains("blank"));
        assert!(profile_prompt_error("a\0b").unwrap().contains("NUL"));
    }

    #[test]
    fn profile_prompt_limit_hint_is_linked_to_create_and_edit_only() {
        let row = ProfileRow::default();
        for action in ["profile.create", "profile.edit"] {
            let html = dialog(action, &row, &Value::Null).into_string();
            assert!(html.contains("aria-describedby=\"profile-prompt-limit\""));
            assert!(html.contains("id=\"profile-prompt-limit\""));
            assert!(html.contains("Up to 4,000 UTF-8 bytes."));
        }
        for action in ["profile.duplicate", "profile.archive"] {
            let html = dialog(action, &row, &Value::Null).into_string();
            assert!(!html.contains("profile-prompt-limit"));
        }
    }

    #[test]
    fn desktop_status_must_match_project_revision_and_saved_profile() {
        let query = json!({"projectId":"p","expectedRevision":3,"id":"builder","profileVersion":4});
        let mut reply = json!({"projectId":"p","revision":3,"desktopProfile":{"id":"builder","version":4,"status":"matched","cliConfigured":true,"loadedSkills":1,"omittedOptional":2}});
        assert!(desktop_check(&query, &reply, false)
            .unwrap()
            .contains("desktop app"));
        assert!(desktop_check(&query, &reply, true)
            .unwrap()
            .contains("Optional skills skipped: 2"));
        for (k, v) in [
            ("id", json!("wrong")),
            ("version", json!(5)),
            ("status", json!("ready")),
            ("loadedSkills", json!(16)),
            ("extraGrant", json!(true)),
        ] {
            let mut other = reply.clone();
            other["desktopProfile"][k] = v;
            assert!(desktop_check(&query, &other, true).is_none());
        }
        reply["desktopProfile"] =
            json!({"id":"builder","version":4,"status":"blocked","reason":"Permission mismatch"});
        assert!(desktop_check(&query, &reply, true)
            .unwrap()
            .contains("Permission mismatch"));
        reply["revision"] = json!(2);
        assert!(desktop_check(&query, &reply, true).is_none());
        reply["revision"] = json!(3);
        reply["projectId"] = json!("another");
        assert!(desktop_check(&query, &reply, true).is_none());
    }

    #[test]
    fn owner_profile_reads_pin_workspace_and_profile_versions() {
        let mut s = Session::default();
        let row = ProfileRow {
            id: "ops:β".into(),
            name: "<name>".into(),
            version: 4,
            ..Default::default()
        };
        s.receive(Workspace {
            project_id: "p".into(),
            revision: 17,
            profiles: vec![row.clone()],
            capabilities: vec!["profile.edit".into(), "profile.detail".into()],
            ..Default::default()
        });
        assert_eq!(
            s.profile_query("ops:β").unwrap(),
            json!({"projectId":"p","id":"ops:β","profileVersion":4,"expectedRevision":17})
        );
        let edit = s
            .profile_command(
                "r".into(),
                "profile.edit",
                "ops:β",
                json!({"profileVersion":400}),
            )
            .unwrap();
        assert_eq!(edit.payload["profileVersion"], 4);
        assert_eq!(edit.expected_revision, Some(17));
        let body = dialog(
            "profile.edit",
            &row,
            &json!({"system_prompt":"</textarea><b>private</b>"}),
        )
        .into_string();
        assert!(!body.contains("<b>private</b>"));
        assert!(!s.render().contains("private</b>"));
        s.deny_access("refresh", 403);
        assert!(s.profile_query("ops:β").is_err());
    }
}
