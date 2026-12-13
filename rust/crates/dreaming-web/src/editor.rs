//! Owner-only controls. Details are fetched on demand and never retained in a workspace.
use super::*;
use maud::{html, Html};

fn choice(id: &str, values: &[&str], current: &str) -> Html {
    html! { select data-field=(id) {
        @for option in values {
            option selected[*option==current] value=(option) { (option.replace('_'," ")) }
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
            label { "Resource ID" input required data-field="resource" value=(text(&row["resource"])); }
            button type="button" data-action="remove-entry" { "Remove permission" }
        }
    }
}

pub fn skill(row: &Value) -> Html {
    html! {
        fieldset {
            legend { "Skill" }
            @for (field,caption) in [("id","Skill ID"),("version","Version"),("digest","SHA-256 digest")] {
                label { (caption) input required data-field=(field) value=(text(&row[field])); }
            }
            label { input type="checkbox" data-field="required" checked[row["required"]==true]; " Required for launch" }
            button type="button" data-action="remove-entry" { "Remove skill" }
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
                button type="button" data-action="close-editor" aria-label="Close profile editor" { "×" }
            }
            form data-action=(action) data-id=(row.id) autocomplete="off" {
                @if !create {
                    small { (row.id) " · v" (row.version) }
                }
                @if archive {
                    p { "Archive “" (row.name) "”? Existing runs keep their pinned configuration. New runs cannot select this profile." }
                } @else {
                    @if !edit { label { "New profile ID" input #new-id required maxlength="128"; } }
                    label { "Name" input #profile-name required maxlength="140" value=(row.name); }
                }
                @if create || edit {
                    label { "Role" (choice("profile-role",&["lead","engineer","reviewer","supervisor"],text(&p["role"]))) }
                    label { "System instructions"
                        textarea #profile-prompt rows="4" required maxlength="4000" { "\n" (text(&p["system_prompt"])) }
                    }
                    p.meta { "Configure a profile, not a credential. Saving a model does not enable a provider." }
                    div.profile-grid {
                        @for (key,caption) in [("provider_instance","Provider instance"),("runtime","Runtime"),("model","Exact model ID"),("reasoning","Reasoning (optional)"),("environment","Environment"),("worktree","Worktree")] {
                            label { (caption) input id=(key) required[key!="reasoning"] value=(text(&p[key])); }
                        }
                    }
                    label { "Permission mode" (choice("profile-mode",&["supervised","ask","full_access"],text(&p["mode"]))) }
                    small { "Permissions describe requests. A runtime must enforce them before launch." }
                    div #grant-items {
                        @for g in p["grants"].as_array().into_iter().flatten() { (grant(g)) }
                    }
                    button type="button" data-action="add-grant" { "+ Permission" }
                    div #skill-items {
                        @for row in p["skills"].as_array().into_iter().flatten() { (skill(row)) }
                    }
                    button type="button" data-action="add-skill" { "+ Skill" }
                    label { input #profile-supervises type="checkbox" checked[p["supervisor_default"]==true]; " Supervisor by default" }
                }
                p #editor-notice role="alert" {}
                button.primary type="submit" { @if archive {"Archive"} @else {"Save profile"} }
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
