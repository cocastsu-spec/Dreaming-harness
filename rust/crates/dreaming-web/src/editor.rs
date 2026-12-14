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
                small { "64 lowercase hex digits, with or without sha256:" }
            }
            label.toggle { input type="checkbox" data-field="required" checked[row["required"]==true]; "Required for launch" }
            button type="button" data-action="remove-entry" { "Remove skill" }
        }
    }
}

fn launch_fields(p: &Value) -> Html {
    html! {
        section {
            strong { "Model and workspace" }
            p.meta { "Enter IDs, not credentials. Saving a model does not connect a provider." }
            div.profile-grid {
                @for (key,caption) in [("provider_instance","Provider instance"),("runtime","Runtime"),("model","Exact model ID"),("reasoning","Reasoning (optional)"),("environment","Environment"),("worktree","Worktree")] {
                    label { (caption) input id=(key) required[key!="reasoning"] spellcheck="false" value=(text(&p[key])); }
                }
            }
        }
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
            p.meta { "Pin each skill to a version and digest. Missing required skills block launch." }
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
                                label { "System instructions"
                                    textarea #profile-prompt rows="3" required maxlength="4000" { "\n" (text(&p["system_prompt"])) }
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
