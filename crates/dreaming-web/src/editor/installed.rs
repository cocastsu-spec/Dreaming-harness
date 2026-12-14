//! Propose one editable digest pin. Installation, saving and dispatch are distinct.
use super::*;

pub(crate) fn controls() -> Html {
    html! {
        p.meta { "Install a reviewed .md file from Project → Install Markdown skill… It may be sent to the provider when you use this profile. Required skills must match at launch." }
        button type="button" #skill-list data-action="skill.list" aria-controls="skill-choices" { "Installed skills" }
        div #skill-choices {}
        small.meta #skill-status role="status" {}
    }
}

fn bare(digest: &str) -> Option<&str> {
    valid_hex(digest.strip_prefix("sha256:")?)
}

fn valid_hex(hex: &str) -> Option<&str> {
    (hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(hex)
}

/// Compare only a complete, canonical pin. A failed or stale check must
/// never be mistaken for a successful lookup of an empty project.
pub(crate) fn comparison(
    digest: &str,
    required: bool,
    lookup: impl FnOnce(&str) -> Option<bool>,
) -> &'static str {
    let Some(hex) = valid_hex(digest.strip_prefix("sha256:").unwrap_or(digest)) else {
        return DIGEST_HINT;
    };
    match lookup(hex) {
        None => "Not checked. Choose Installed skills to compare.",
        Some(true) => "Last check: exact match.",
        Some(false) if required => "Required · no exact match at last check.",
        Some(false) => "Optional · no exact match at last check.",
    }
}

pub(crate) fn list(project: &str, revision: u64, data: Value) -> Option<(usize, Html)> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        digest: String,
        bytes: u32,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Index {
        project_id: String,
        revision: u64,
        installed_skills: Vec<File>,
    }

    let index: Index = serde_json::from_value(data).ok()?;
    let rows = index.installed_skills;
    if index.project_id != project
        || index.revision != revision
        || rows.len() > 256
        || rows
            .iter()
            .any(|row| bare(&row.digest).is_none() || !(1..=65_536).contains(&row.bytes))
    {
        return None;
    }
    Some((
        rows.len(),
        html! {
            @if !rows.is_empty() {
                label { "Project skill"
                    select #installed-skill data-project=(project) data-revision=(revision) {
                        option value="" selected { "Choose a digest…" }
                        @for row in rows {
                            option value=(&row.digest) title=(&row.digest) {
                                (&row.digest[7..19]) "… · " (row.bytes) " bytes"
                            }
                        }
                    }
                }
                button type="button" #skill-use data-action="skill.use" { "Add to profile" }
            }
        },
    ))
}

pub(crate) fn proposal(digest: &str, rows: &[Value]) -> Result<Html, &'static str> {
    let hex = bare(digest).ok_or("Choose an installed skill first.")?;
    let id = format!("skill-{}", &hex[..12]);
    if rows.len() >= 16 {
        return Err("This profile already has 16 skills. Remove one to add another.");
    }
    for row in rows {
        let prev = text(&row["digest"]);
        if prev == digest || prev == hex {
            return Err("This skill is already in the profile.");
        }
        if row["id"] == id {
            return Err("Change the existing skill ID before adding this skill.");
        }
    }
    Ok(skill(
        &json!({"digest":digest, "id":id, "version":"1", "required":true}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_only_complete_pins_and_distinguish_missing_from_unchecked() {
        let hex = "a".repeat(64);
        let lookup = |value: &str| Some(value == hex);
        for pin in [&hex, &format!("sha256:{hex}")] {
            assert_eq!(comparison(pin, true, lookup), "Last check: exact match.");
            assert!(comparison(pin, false, |_| None).starts_with("Not checked"));
            assert!(comparison(pin, true, |_| Some(false)).starts_with("Required"));
        }
        let nearby = format!("{}b", &hex[..63]);
        assert!(comparison(&nearby, false, lookup).starts_with("Optional"));
        for bad in [
            "",
            &hex[..12],
            &hex.to_uppercase(),
            &format!("\"{}", &hex[1..]),
            &format!("sha256:sha256:{hex}"),
        ] {
            assert_eq!(
                comparison(bad, false, |_| panic!("invalid lookup")),
                DIGEST_HINT
            );
        }
    }
    #[test]
    fn verifier_stays_with_the_current_project_and_rejects_hidden_metadata() {
        let hash = format!("sha256:{}", "a".repeat(64));
        let data =
            json!({"projectId":"p","revision":4,"installedSkills":[{"digest":hash,"bytes":23}]});
        let (count, view) = list("p", 4, data.clone()).unwrap();
        assert_eq!(count, 1);
        let view = view.into_string();
        assert!(view.contains("aaaaaaaaaaaa… · 23 bytes") && view.contains(&hash));
        assert!(controls().into_string().contains("Installed skills"));
        assert!(list("p", 3, data.clone()).is_none());
        assert!(list("q", 4, data.clone()).is_none());
        for (k, v) in [
            ("bytes", json!(0)),
            ("bytes", json!(65537)),
            ("digest", json!("<tag>")),
            ("body", json!("leak")),
        ] {
            let mut x = data.clone();
            x["installedSkills"][0][k] = v;
            assert!(list("p", 4, x).is_none());
        }
    }
    #[test]
    fn no_permission_or_implicit_change_and_no_duplicates() {
        let hash = format!("sha256:{}", "b".repeat(64));
        let html = proposal(&hash, &[]).unwrap().into_string();
        assert!(
            html.contains(&hash) && html.contains("skill-bbbbbbbbbbbb") && html.contains("checked")
        );
        assert!(!html.contains("grant") && !html.contains("submit"));
        assert!(proposal(&hash, &[json!({"digest":hash})]).is_err());
        assert!(proposal(&hash, &[json!({"digest":&hash[7..]})]).is_err());
        assert!(proposal(&hash, &[json!({"id":"skill-bbbbbbbbbbbb"})]).is_err());
        assert!(proposal(&hash, &vec![Value::Null; 16]).is_err());
        assert!(proposal("", &[]).is_err());
    }
}
