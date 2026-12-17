//! An index into a reported patch, never a file lookup or an applied-change
//! claim. Keep the exact provider text once. Unsupported formats, truncated
//! payloads and ambiguous paths remain readable in a single raw disclosure.
use super::*;

const MAX_BYTES: usize = 32_768; // Codex receipt body limit, before the truncation marker.
const MAX_FILES: usize = 64;
// Keep short lists a single Tab away. Longer reviews can span several screens.
const FIND_FILES: usize = 8;
const MAX_LINES: usize = 2_048;

impl Thread {
    /// Compare only a complete, bounded, current-turn text patch. Never feed
    /// provider paths to the host or infer file identity from partial output.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn reported_names(&self) -> Option<Vec<&str>> {
        let index = self.latest_patch()?;
        if self.cockpit_pin.is_some()
            || self.messages[index + 1..].iter().any(|m| m.role == "user")
            || !self.messages[..index]
                .iter()
                .rev()
                .take(2048)
                .any(|m| m.role == "user")
        {
            return None;
        }
        let body = self.messages[index].text.strip_prefix("Diff\n")?;
        if body.len() > MAX_BYTES || body.lines().take(MAX_LINES + 1).count() > MAX_LINES {
            return None;
        }
        Some(files(body)?.into_iter().map(|file| file.path).collect())
    }

    /// Evidence only: unlike Latest diff, require one complete patch within
    /// the bounded newest user turn. Never reuse a prior turn's patch.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn evidence_patch(&self) -> Option<(usize, Vec<&str>)> {
        let mut patch = None;
        for (i, message) in self.messages.iter().enumerate().rev().take(2048) {
            if message.role == "user" {
                return patch;
            }
            if message.role != "tool" {
                continue;
            }
            if let Some(body) = message.text.strip_prefix("Diff\n") {
                if patch.is_some()
                    || body.len() > MAX_BYTES
                    || body.ends_with("\n[truncated]")
                    || body.lines().take(MAX_LINES + 1).count() > MAX_LINES
                {
                    return None;
                }
                patch = Some((i, files(body)?.into_iter().map(|f| f.path).collect()));
            }
        }
        None
    }

    /// Only ordinary settled conversations. In the supported protocol a
    /// final patch is a terminal tool message. Look back only through recent
    /// receipts, without reading whole output strings or running during Stop.
    pub(crate) fn latest_patch(&self) -> Option<usize> {
        if !self.settled_workspace() {
            return None;
        }
        self.messages
            .iter()
            .enumerate()
            .rev()
            .take(2_048)
            .find(|(_, m)| m.role == "tool" && m.text.starts_with("Diff\n") && m.text.len() > 5)
            .map(|(i, _)| i)
    }
}

struct File<'a> {
    path: &'a str,
    text: &'a str,
    added: usize,
    removed: usize,
}

fn length(range: &str) -> Option<usize> {
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    start.parse::<usize>().ok()?;
    count.parse().ok()
}

fn section(text: &str) -> Option<File<'_>> {
    let mut lines = text.lines();
    let header = lines.next()?;
    // Label only a normal text patch with agreeing old/new names. A rename,
    // binary blob, combined diff or quoted Git path can have different rules.
    let before = lines.find(|s| {
        !s.starts_with("index ")
            && !s.starts_with("new file mode ")
            && !s.starts_with("deleted file mode ")
    })?;
    let a = before.strip_prefix("--- ")?.trim_end_matches('\t');
    let b = lines.next()?.strip_prefix("+++ ")?.trim_end_matches('\t');
    let path = if a == "/dev/null" {
        b.strip_prefix("b/")?
    } else {
        let name = a.strip_prefix("a/")?;
        if b != "/dev/null" && b.strip_prefix("b/")? != name {
            return None;
        }
        name
    };
    if path.len() > 512
        || path.trim() != path
        || path.contains(['\\', '"', ':'])
        || path.split('/').any(|s| matches!(s, "" | "." | ".."))
        || path.chars().any(char::is_control)
        || approval::visible(path) != path
        || header != format!("diff --git a/{path} b/{path}")
    {
        return None;
    }

    // Count only actual hunk lines, not file headers. On a malformed boundary
    // discard the entire index rather than showing a partial file list.
    let (mut old, mut new) = (0usize, 0usize);
    let (mut added, mut removed) = (0, 0);
    let mut can_mark = false;
    for line in lines {
        if line == "\\ No newline at end of file" && can_mark {
            can_mark = false;
            continue;
        }
        if old == 0 && new == 0 {
            let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
            let (left, right) = ranges.split_once(" +")?;
            old = length(left)?;
            new = length(right)?;
            can_mark = false;
            continue;
        }
        match line.as_bytes().first()? {
            b'-' => {
                old = old.checked_sub(1)?;
                removed += 1;
            }
            b'+' => {
                new = new.checked_sub(1)?;
                added += 1;
            }
            b' ' => {
                old = old.checked_sub(1)?;
                new = new.checked_sub(1)?;
            }
            _ => return None,
        }
        can_mark = true;
    }
    (old == 0 && new == 0 && added + removed > 0).then_some(File {
        path,
        text,
        added,
        removed,
    })
}

fn files(mut body: &str) -> Option<Vec<File<'_>>> {
    let mut sections: Vec<File<'_>> = Vec::new();
    while !body.is_empty() {
        if sections.len() == MAX_FILES {
            return None;
        }
        let end = body.find("\ndiff --git ").map_or(body.len(), |i| i + 1);
        let file = section(&body[..end])?;
        if sections.iter().any(|s| s.path == file.path) {
            return None;
        }
        sections.push(file);
        body = &body[end..];
    }
    (!sections.is_empty()).then_some(sections)
}

fn code(body: &str, decorate: bool) -> Html {
    let mut hunk = false;
    html! {
        code dir="ltr" tabindex="0" aria-label="Reported diff" {
            @if decorate {
                @for line in body.split_inclusive('\n') {
                    @let shade = match line.as_bytes().first() {
                        Some(b'+') if hunk || !line.starts_with("+++ ") => "add",
                        Some(b'-') if hunk || !line.starts_with("--- ") => "remove",
                        Some(b'@') if line.starts_with("@@") => { hunk = true; "hunk" },
                        _ => "",
                    };
                    @if shade.is_empty() { (line) } @else { span class=(shade) { (line) } }
                }
            } @else { (body) }
        }
    }
}

fn title(file: &File<'_>) -> Html {
    html! {
        span.diff-stat {
            span.add { "+" (file.added) } " " span.remove { "−" (file.removed) }
        }
        bdi dir="ltr" { (file.path) }
    }
}

pub(super) fn render(body: &str) -> Html {
    let decorate = body.len() <= MAX_BYTES && body.lines().take(MAX_LINES + 1).count() <= MAX_LINES;
    let files = if decorate { files(body) } else { None };
    html! {
        details.tool data-kind="diff" {
            summary {
                strong { "Reported diff" }
                @match files.as_deref() {
                    Some([file]) => { (title(file)) }
                    Some(list) => { (list.len()) " files" }
                    None if body.ends_with("\n[truncated]") => { "Truncated · raw patch" }
                    None => { "Raw patch" }
                }
            }
            small { "Provider output, not checked against local files." }
            @match files.as_deref() {
                Some([file]) => { (code(file.text, true)) }
                Some(list) => {
                    @if list.len() >= FIND_FILES {
                        div.diff-find {
                            input type="search" dir="ltr" placeholder="Find a file in this diff"
                                aria-label="Find a file in this diff" maxlength="512"
                                autocomplete="off" autocapitalize="off" spellcheck="false";
                            output aria-live="polite" { (list.len()) " files" }
                            kbd { "↑ ↓ · Enter" }
                            div.diff-nav role="group" aria-label="Reported diff files" {
                                button type="button" data-diff-step="previous" aria-label="Previous visible file" { "Previous" }
                                button type="button" data-diff-step="next" aria-label="Next visible file" { "Next" }
                            }
                        }
                    }
                    @for file in list {
                        details.diff-file {
                            summary { (title(file)) }
                            (code(file.text, true))
                        }
                    }
                }
                None => { (code(body, decorate)) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGE: &str = "diff --git a/src/β.rs b/src/β.rs\n--- a/src/β.rs\n+++ b/src/β.rs\n@@ -1,2 +1,2 @@ fn run()\n context\n--- body\n+++ body\n@@ -8 +8 @@\n-last\n\\ No newline at end of file\n+<b>new</b>\n\\ No newline at end of file\n";
    const CREATE: &str = "diff --git a/a b/c.rs b/a b/c.rs\nnew file mode 100644\nindex 0000000..ac3fa77\n--- /dev/null\n+++ b/a b/c.rs\t\n@@ -0,0 +1 @@\n+new\n";
    const DELETE: &str = "diff --git a/old b/old\ndeleted file mode 100644\n--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-removed";

    #[test]
    fn separate_paths_from_hunk_lines_and_preserve_every_byte_once() {
        let raw = format!("{CHANGE}{CREATE}{DELETE}");
        let result = files(&raw).unwrap();
        assert_eq!(result.iter().map(|s| s.text).collect::<String>(), raw);
        assert_eq!(
            result
                .iter()
                .map(|s| (s.path, s.added, s.removed))
                .collect::<Vec<_>>(),
            [("src/β.rs", 2, 2), ("a b/c.rs", 1, 0), ("old", 0, 1)]
        );
        let html = render(&raw).into_string();
        assert_eq!(html.matches("class=\"diff-file\"").count(), 3);
        assert_eq!(html.matches("&lt;b&gt;new&lt;/b&gt;").count(), 1);
        assert!(!html.contains("<b>"));
        assert!(html.contains("class=\"remove\">--- body"));
        assert!(html.contains("class=\"add\">+++ body"));
        for tag in ["href=", "data-action=", "<button", "id="] {
            assert!(!html.contains(tag));
        }
        let single = render(CHANGE).into_string();
        assert!(!single.contains("class=\"diff-file\""));
        assert_eq!(single.matches("<details").count(), 1);
        assert!(single.contains("src/β.rs"));
    }

    #[test]
    fn avoid_partial_or_misleading_indexes_and_dont_infer_distinct_paths() {
        for bad in [
            CHANGE.replace("src/β.rs", "../../private"),
            CHANGE.replace("src/β.rs", "\u{202e}txt.rs"),
            CHANGE.replace("src/β.rs", "C:\\repo\\a"),
            CHANGE.replace("+++ b/src/β.rs", "+++ b/other"),
            CHANGE.replace("@@ -1,2", "@@ -1,3"),
            CHANGE.replace("@@ -8 +8 @@", "@@ -8,99 +8 @@"),
            CHANGE.replace("--- body", "invalid"),
            format!("{CHANGE}[truncated]"),
            format!("{CHANGE}{CHANGE}"),
            format!("{CHANGE}diff --git a/image b/image\nBinary files differ"),
            format!("not-a-header\n{CHANGE}"),
        ] {
            let raw = format!("{CREATE}{bad}");
            assert!(files(&raw).is_none());
            let html = render(&raw).into_string();
            assert_eq!(html.matches("<code").count(), 1);
            assert!(!html.contains("class=\"diff-file\""));
            assert!(html.contains("Raw patch") || html.contains("Truncated · raw patch"));
            assert!(html.contains("diff --git a/a b/c.rs b/a b/c.rs"));
        }
    }

    #[test]
    fn only_search_complete_long_lists_of_validated_filenames() {
        let section = |n: usize| CREATE.replace("a b/c.rs", &format!("file <tag>{n}.rs"));
        let mut patch = (0..FIND_FILES - 1).map(section).collect::<String>();
        assert!(!render(&patch).into_string().contains("diff-find"));
        patch.push_str(&section(FIND_FILES - 1));
        let html = render(&patch).into_string();
        assert_eq!(html.matches("class=\"diff-find\"").count(), 1);
        assert_eq!(html.matches("class=\"diff-file\"").count(), FIND_FILES);
        assert_eq!(html.matches("data-diff-step=").count(), 2);
        assert!(!html.contains("href=") && !html.contains("data-action="));
        assert!(html.contains("file &lt;tag&gt;0.rs"));
        assert!(!html.contains("<tag>"));
        for invalid in [
            section(0),
            section(99).replace("file", "../file"),
            "[truncated]".into(),
        ] {
            let raw = render(&format!("{patch}{invalid}")).into_string();
            assert!(!raw.contains("diff-find") && !raw.contains("diff-file"));
        }
    }

    #[test]
    fn unsupported_or_large_receipts_stay_visible_without_unbounded_decoration() {
        let many = (0..=MAX_FILES)
            .map(|i| CHANGE.replace("src/β.rs", &format!("src/{i}")))
            .collect::<String>();
        assert!(files(&many).is_none());
        let raw = "+<literal>\n".repeat(MAX_LINES + 1);
        let html = render(&raw).into_string();
        assert_eq!(html.matches("+&lt;literal&gt;").count(), MAX_LINES + 1);
        assert!(!html.contains("class=\"add\""));
        let long = format!("{CREATE}{}\n[truncated]", "λ".repeat(MAX_BYTES / 2));
        let html = render(&long).into_string();
        assert!(html.contains("Truncated") && html.contains("[truncated]"));
        assert!(!html.contains("class=\"diff-file\""));
        let path = CHANGE.replace("src/β.rs", "<span> & \'README\'");
        let html = render(&path).into_string();
        assert!(html.contains("&lt;span&gt; &amp;"));
        assert!(!html.contains("<span> &"));
    }
}
