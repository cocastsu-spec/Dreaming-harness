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

// Only the bounded, accepted digest metadata; never a file path, body or
// proof that a skill will be loaded at a later launch.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerifiedFile {
    pub(crate) digest: String,
    pub(crate) bytes: u32,
}

fn verified_rows(rows: &[VerifiedFile]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    rows.len() <= 256 && rows.iter().all(|row| {
        bare(&row.digest).is_some()
            && (1..=65_536).contains(&row.bytes)
            && seen.insert(row.digest.as_str())
    })
}

// Preserve the ordinary 12-hex caption. When two verified pins share
// it, extend only as far as their exact unique prefix (at most 64 hex).
fn caption(row: &VerifiedFile, rows: &[VerifiedFile]) -> String {
    let hex = &row.digest[7..];
    let shared = rows.iter().filter(|other| other.digest != row.digest)
        .map(|other| hex.bytes().zip(other.digest[7..].bytes())
            .take_while(|(a,b)| a == b).count())
        .max().unwrap_or(0);
    let shown = 12.max(shared + 1);
    format!("{}{} · {} bytes", &hex[..shown],
        if shown < 64 { "…" } else { "" }, row.bytes)
}

// A missing, stale, malformed or duplicate selection proves nothing.
// This is used only with the exact current dialog's already accepted list.
pub(crate) fn selected_metadata<'a>(
    rows: &'a [VerifiedFile],
    selected: &str,
    current: bool,
) -> Option<&'a VerifiedFile> {
    if !current || bare(selected).is_none() || !verified_rows(rows) {
        return None;
    }
    rows.iter().find(|row| row.digest == selected)
}

pub(crate) const SELECTION_HINT: &str = "Choose a verified digest to review before adding.";

pub(crate) fn size_note(row: &VerifiedFile) -> String {
    format!("{} bytes · Last verified list; check the full digest before adding.", row.bytes)
}

pub(crate) fn list(project: &str, revision: u64, data: Value) -> Option<(usize, Html)> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Index {
        project_id: String,
        revision: u64,
        installed_skills: Vec<VerifiedFile>,
    }

    // serde structs can also accept positional sequences. The actual
    // private verified-list producer sends only a map and an array of maps.
    if !data.is_object() {
        return None;
    }
    let offered = data.get("installedSkills")?.as_array()?;
    if offered.len() > 256 || offered.iter().any(|row| !row.is_object()) {
        return None;
    }
    let index: Index = serde_json::from_value(data).ok()?;
    let rows = index.installed_skills;
    if index.project_id != project
        || index.revision != revision
        || !verified_rows(&rows)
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
                        @for row in &rows {
                            option value=(&row.digest) title=(&row.digest) data-bytes=(row.bytes) {
                                (caption(row, &rows))
                            }
                        }
                    }
                }
                p.meta { "Selected exact digest" }
                // Non-form-associated selectable text: reviewing or copying
                // this digest must not create an implicit profile Save.
                code.context-note #installed-skill-digest dir="ltr" tabindex="0"
                    aria-label="Selected exact digest" aria-describedby="installed-skill-selection-status" {}
                small.meta #installed-skill-selection-status role="status" { (SELECTION_HINT) }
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
    fn installed_skill_captions_are_distinct_and_exact_digest_is_visible_before_add() {
        let a = format!("sha256:{}b{}", "a".repeat(12), "0".repeat(51));
        let b = format!("sha256:{}c{}", "a".repeat(12), "0".repeat(51));
        let rows = vec![
            VerifiedFile { digest: a.clone(), bytes: 37 },
            VerifiedFile { digest: b.clone(), bytes: 37 },
        ];
        assert!(verified_rows(&rows));
        assert_eq!(caption(&rows[0], &rows), "aaaaaaaaaaaab… · 37 bytes");
        assert_eq!(caption(&rows[1], &rows), "aaaaaaaaaaaac… · 37 bytes");
        let data = json!({"projectId":"p","revision":4,"installedSkills":[
            {"digest":a,"bytes":37},{"digest":b,"bytes":37}]});
        let (_, markup) = list("p", 4, data).unwrap();
        let html = markup.into_string();
        let exact = html.find("Selected exact digest").unwrap();
        assert!(exact < html.find("Add to profile").unwrap());
        let digest_id = html.find("id=\"installed-skill-digest\"").unwrap();
        let tag = &html[html[..digest_id].rfind('<').unwrap()..];
        let tag = &tag[..tag.find('>').unwrap() + 1];
        assert!(tag.starts_with("<code ") && tag.contains("tabindex=\"0\""));
        assert!(!tag.contains("contenteditable") && !tag.contains("form="));
        assert!(!html.contains("<input") && !html.contains("type=\"submit\""));
        assert!(html.contains("data-bytes=\"37\""));
        assert!(html.contains("aaaaaaaaaaaab… · 37 bytes") && html.contains("aaaaaaaaaaaac… · 37 bytes"));
        let chosen = selected_metadata(&rows, &rows[1].digest, true).unwrap();
        assert_eq!(chosen.digest, rows[1].digest);
        assert_eq!(chosen.bytes, 37);
        assert_eq!(size_note(chosen), "37 bytes · Last verified list; check the full digest before adding.");
        // Even a common 63-hex prefix gets a bounded distinct full caption.
        let near = vec![
            VerifiedFile { digest: format!("sha256:{}a", "f".repeat(63)), bytes: 37 },
            VerifiedFile { digest: format!("sha256:{}b", "f".repeat(63)), bytes: 37 },
        ];
        assert_eq!(caption(&near[0], &near), format!("{}a · 37 bytes", "f".repeat(63)));
        assert_ne!(caption(&near[0], &near), caption(&near[1], &near));
    }

    #[test]
    fn installed_skill_selection_retires_stale_and_rejects_missing_malformed_or_duplicate() {
        let hash = format!("sha256:{}", "b".repeat(64));
        let row = VerifiedFile { digest: hash.clone(), bytes: 19 };
        assert!(selected_metadata(&[row.clone()], &hash, true).is_some());
        assert!(selected_metadata(&[row.clone()], &hash, false).is_none());
        assert!(selected_metadata(&[row.clone()], "", true).is_none());
        assert!(selected_metadata(&[row.clone()], &hash[7..], true).is_none());
        assert!(selected_metadata(&[row.clone()], &format!("sha256:{}", "c".repeat(64)), true).is_none());
        assert!(selected_metadata(&[row.clone(), row.clone()], &hash, true).is_none());
        assert!(selected_metadata(&[row.clone(), VerifiedFile { digest: "invalid".into(), bytes: 19 }], &hash, true).is_none());
        assert!(selected_metadata(&[VerifiedFile { digest: hash.clone(), bytes: 0 }], &hash, true).is_none());
        assert!(selected_metadata(&[VerifiedFile { digest: hash.clone(), bytes: 65537 }], &hash, true).is_none());
        let duplicate = json!({"projectId":"p","revision":4,"installedSkills":[
            {"digest":hash,"bytes":19},{"digest":hash,"bytes":20}]});
        assert!(list("p",4,duplicate).is_none());
    }

    #[test]
    fn installed_skill_browser_review_is_owned_and_not_an_implicit_draft_change() {
        let source = include_str!("../browser/skills.rs");
        let owned = &source[source.find("fn preview_fields(").unwrap()
            ..source.find("fn read_selection(").unwrap()];
        assert!(owned.contains("dialog.has_attribute(\"open\")")
            && owned.contains("choices.contains(Some(target))")
            && owned.contains("current(&choices)") && owned.contains("current(target)")
            && owned.contains("digest.tag_name() != \"CODE\"")
            && owned.contains("digest.has_attribute(\"contenteditable\")"));
        let update = &source[source.find("fn refresh_selection(").unwrap()
            ..source.find("pub(super) fn input(").unwrap()];
        assert!(update.contains("set_text_content") && update.contains("read_selection"));
        assert!(!update.contains("set_value") && !update.contains("action("));
        assert!(!update.contains("editor_dom::append") && !update.contains("picker::post"));
        let add = &source[source.find("pub(super) fn add(").unwrap()..];
        assert!(add.find("shown.text_content().as_deref() != Some(row.digest.as_str())").unwrap()
            < add.find("installed::proposal").unwrap());
        assert!(add.find("installed::proposal").unwrap()
            < add.find("editor_dom::append").unwrap());
        let clear = &source[source.find("fn clear(").unwrap()..source.find("pub(super) fn invalidate(").unwrap()];
        assert!(clear.find("shown.set_text_content(None)").unwrap()
            < clear.find("set_inner_html(\"\")").unwrap());
    }

    #[test]
    fn installed_skill_list_requires_object_root_and_object_rows_before_typed_decode() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let row = json!({"digest":digest,"bytes":17});
        let shape = |rows: Value| json!({"projectId":"p","revision":4,"installedSkills":rows});
        assert!(list("p", 4, shape(json!([row.clone()]))).is_some());
        assert!(list("p", 4, json!(["p",4,[row.clone()]])).is_none());
        assert!(list("p", 4, shape(json!([[digest,17]]))).is_none());
        assert!(list("p", 4, shape(json!([row.clone(), [digest,17]]))).is_none());
        assert!(list("p", 4, shape(json!({"digest":digest,"bytes":17}))).is_none());
        assert!(list("p", 4, shape(Value::Null)).is_none());
        let oversize = Value::Array(vec![row; 257]);
        assert!(list("p", 4, shape(oversize)).is_none());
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
