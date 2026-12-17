//! Presentation metadata under the existing authenticated project owner.
//! No provider session is called, resumed, or changed by rename.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Rename {
    project_id: String,
    thread_id: String,
    turn_id: String,
    title_revision: u32,
    #[serde(default)]
    archive_revision: u32,
    title: String,
}

pub(super) async fn rename(State(host): State<Host>, Json(req): Json<Rename>) -> Response {
    run(host, move |h, history| save(h, history, req)).await
}

impl Rename {
    fn validated_title(&self) -> Result<&str, Error> {
        let title = self.title.trim();
        if title.is_empty()
            || title.chars().count() > 80
            || self.title.chars().any(|c| {
                c.is_control()
                    || matches!(
                        c,
                        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' |
                            '\u{2066}'..='\u{2069}' | '\u{feff}'
                    )
            })
        {
            return Err(Error::Rejected(
                "Use 1–80 printable characters on one line.",
            ));
        }
        Ok(title)
    }

    fn eligible(&self, t: &Thread) -> bool {
        !self.turn_id.is_empty()
            && !t.archived
            && t.archive_revision == self.archive_revision
            && t.supervisor_for.is_none()
            && t.cockpit_pin.is_none()
            && t.title_revision == self.title_revision
            && t.turn_id == self.turn_id
            && !t.stopping
            && t.approval.is_none()
            && matches!(t.status.as_str(), "completed" | "failed" | "interrupted")
    }
}

fn save(host: &Host, data: &mut History, req: Rename) -> ResultView {
    if req.project_id != host.native.project || req.thread_id.is_empty() {
        return Err(Error::Conflict);
    }
    let title = req.validated_title()?;
    let mut rows = data
        .threads
        .iter()
        .enumerate()
        .filter(|(_, t)| t.id == req.thread_id);
    let (i, t) = rows.next().ok_or(Error::Conflict)?;
    if rows.next().is_some() || !req.eligible(t) || data.active.contains_key(&t.turn_id) {
        return Err(Error::Conflict);
    }
    if t.title != title {
        let revision = t.title_revision.checked_add(1).ok_or(Error::Conflict)?;
        let t = &mut data.threads[i];
        let previous = std::mem::replace(&mut t.title, title.to_owned());
        t.title_revision = revision;
        if let Err(error) = persist(host, data) {
            data.threads[i].title = previous;
            data.threads[i].title_revision = req.title_revision;
            return Err(error);
        }
    }
    let t = &data.threads[i];
    Ok(
        json!({"projectId":req.project_id, "threadId":t.id, "turnId":t.turn_id,
        "titleRevision":t.title_revision, "title":t.title}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_title_is_one_line_and_retains_unicode() {
        let mut req = Rename {
            project_id: "p".into(),
            thread_id: "t".into(),
            turn_id: "turn".into(),
            title_revision: 0,
            archive_revision: 0,
            title: "  Đối chiếu 👩‍💻 <ok>  ".into(),
        };
        assert_eq!(req.validated_title().unwrap(), "Đối chiếu 👩‍💻 <ok>");
        for invalid in [
            "".into(),
            "  ".into(),
            "a\n".into(),
            "b\u{202e}a".into(),
            "line\u{2028}next".into(),
            "字".repeat(81),
        ] {
            req.title = invalid;
            assert!(req.validated_title().is_err());
        }
        req.title = "💡".repeat(80);
        assert!(req.validated_title().is_ok());
    }
}
