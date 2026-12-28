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
        patch_names(body)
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
                patch = Some((i, patch_names(body)?));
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

// A nonempty range starts at a one-based line. An empty range names the
// boundary *after* that line (including 0 before the first line).
fn hunk_range(range: &str) -> Option<std::ops::Range<usize>> {
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    let start = start.parse::<usize>().ok()?;
    let count = count.parse::<usize>().ok()?;
    let begin = if count == 0 { start } else { start.checked_sub(1)? };
    Some(begin..begin.checked_add(count)?)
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
    let (mut old_end, mut new_end) = (0, 0);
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
            let left = hunk_range(left)?;
            let right = hunk_range(right)?;
            // A nonexistent side has one boundary (0) and no lines.
            if (a == "/dev/null" && left != (0..0)) || (b == "/dev/null" && right != (0..0)) {
                return None;
            }
            if left.start < old_end || right.start < new_end {
                return None;
            }
            old_end = left.end;
            new_end = right.end;
            old = left.len();
            new = right.len();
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

// Both evidence consumers require a complete index, never a valid prefix.
#[cfg(any(test, target_arch = "wasm32"))]
fn patch_names(body: &str) -> Option<Vec<&str>> {
    Some(files(body)?.into_iter().map(|file| file.path).collect())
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
                                aria-description="With focus in this search field and at least one visible match, Down Arrow focuses the first matching file and Up Arrow the last. Enter opens the first and Shift+Enter the last. While this field is focused, Escape clears a nonempty search even if no files match."
                                autocomplete="off" autocapitalize="off" spellcheck="false";
                            output aria-live="polite" { (list.len()) " files" }
                            kbd { "↑ ↓ · Enter" }
                            div.diff-nav role="group" aria-label="Reported diff files" {
                                button type="button" data-diff-step="previous" aria-label="Previous visible file" { "Previous" }
                                button type="button" data-diff-step="next" aria-label="Next visible file" { "Next" }
                                button type="button" data-diff-step="expand" { "Expand visible files" }
                                button type="button" data-diff-step="collapse" { "Collapse visible files" }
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
                None => { (code(body, false)) }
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
    fn accepts_touching_ranges_and_resets_at_each_file() {
        for hunks in [
            "@@ -1 +1 @@\n-a\n+b\n@@ -2 +2 @@\n-c\n+d\n",
            "@@ -3,0 +4 @@\n+b\n@@ -4 +5 @@\n-c\n+d\n",
            "@@ -4 +3,0 @@\n-b\n@@ -5 +4 @@\n-c\n+d\n",
            "@@ -3,0 +4 @@\n+b\n@@ -3,0 +5 @@\n+c\n",
            "@@ -4 +3,0 @@\n-b\n@@ -5 +3,0 @@\n-c\n",
        ] {
            // The second file starts back at 1; checked range history is
            // per file, not per message. CREATE/DELETE exercise both 0,0 sides.
            let raw = format!("diff --git a/x b/x\n--- a/x\n+++ b/x\n{hunks}{CHANGE}{CREATE}{DELETE}");
            assert_eq!(
                patch_names(&raw).unwrap(),
                ["x", "src/β.rs", "a b/c.rs", "old"]
            );
        }
    }

    #[test]
    fn bad_coordinates_in_a_later_file_retire_the_whole_index() {
        let first = CREATE.replace("+new\n", "+<one&two>\n");
        let raw_with = |hunks: &str| format!("{first}diff --git a/x b/x\n--- a/x\n+++ b/x\n{hunks}");
        let valid = raw_with("@@ -3,2 +3,2 @@\n a\n b\n@@ -5 +5 @@\n-c\n+d\n");
        assert_eq!(patch_names(&valid).unwrap(), ["a b/c.rs", "x"]);
        assert!(render(&valid).into_string().contains("2 files"));

        // Each body consumes the declared counts: the coordinate, not the
        // body length, must prevent structured rendering and evidence names.
        for bad in [
            "@@ -3 +3 @@\n-a\n+b\n@@ -3 +3 @@\n-a\n+b\n",
            "@@ -3,2 +3,2 @@\n a\n b\n@@ -4 +5 @@\n-c\n+d\n",
            "@@ -3,2 +3,2 @@\n a\n b\n@@ -5 +4 @@\n-c\n+d\n",
            "@@ -6 +6 @@\n-a\n+b\n@@ -1 +1 @@\n-c\n+d\n",
            "@@ -3,0 +4 @@\n+b\n@@ -2,0 +5 @@\n+c\n",
            "@@ -4 +3,0 @@\n-b\n@@ -5 +2,0 @@\n-c\n",
            "@@ -0 +1 @@\n-a\n+b\n",
            "@@ -1 +0 @@\n-a\n+b\n",
        ] {
            let raw = raw_with(bad);
            assert!(patch_names(&raw).is_none());
            let html = render(&raw).into_string();
            let plain = code(&raw, false).into_string();
            assert_eq!(html.matches(plain.as_str()).count(), 1);
            assert_eq!(html.matches("<code").count(), 1);
            assert_eq!(html.matches("&lt;one&amp;two&gt;").count(), 1);
            assert!(html.contains("Raw patch"));
            assert!(!html.contains("diff-file") && !html.contains("diff-stat"));
            assert!(!html.contains("diff-find"));
            for marker in ["class=\"add\"", "class=\"remove\"", "class=\"hunk\""] {
                assert!(!html.contains(marker), "{marker}");
            }
        }
    }

    #[test]
    fn null_file_side_requires_the_origin_for_render_and_evidence() {
        let thread = |raw: &str| -> Thread {
            serde_json::from_value(json!({
                "id":"id","turnId":"t","title":"Fixture","provider":"codex",
                "mode":"workspace-write","status":"completed","stopping":false,
                "messages":[{"role":"user","text":"review"},
                            {"role":"tool","text":format!("Diff\n{raw}")}]
            })).unwrap()
        };
        let valid = format!("{CHANGE}{CREATE}{DELETE}");
        let t = thread(&valid);
        let names = vec!["src/β.rs", "a b/c.rs", "old"];
        assert_eq!(t.reported_names().unwrap(), names);
        assert_eq!(t.evidence_patch(), Some((1, names)));
        assert!(render(&valid).into_string().contains("3 files"));

        // Each contradiction still consumes exactly its declared line counts.
        // Check a later file (no partial index) and a later hunk as well.
        for bad in [
            CREATE.replace("-0,0 +1 @@\n+new", "-1 +1 @@\n-old\n+new"),
            DELETE.replace("-1 +0,0 @@\n-removed", "-1 +1 @@\n-removed\n+new"),
            format!("{CREATE}@@ -1,0 +2 @@\n+another\n"),
            format!("{DELETE}\n@@ -2 +1,0 @@\n-another\n"),
        ] {
            let raw = format!("{CHANGE}{bad}");
            let t = thread(&raw);
            assert!(t.reported_names().is_none() && t.evidence_patch().is_none());
            let html = render(&raw).into_string();
            assert!(html.contains("Raw patch"));
            assert_eq!(html.matches("<code").count(), 1);
            assert_eq!(html.matches(code(&raw, false).into_string().as_str()).count(), 1);
            assert_eq!(html.matches("&lt;b&gt;new&lt;/b&gt;").count(), 1);
            assert!(!html.contains("diff-file") && !html.contains("diff-stat"));
        }
    }

    #[test]
    fn hunk_coordinates_reject_parse_and_endpoint_overflow() {
        let max = usize::MAX;
        let too_large = (max as u128 + 1).to_string();
        assert!(hunk_range(&too_large).is_none());
        assert!(hunk_range(&format!("1,{too_large}")).is_none());
        assert_eq!(hunk_range(&max.to_string()), Some((max - 1)..max));
        assert_eq!(hunk_range(&format!("{max},0")), Some(max..max));

        // All body counts fit. Only computing the second line's end overflows.
        for header in [format!("-{max},2 +1,2"), format!("-1,2 +{max},2")] {
            let raw = format!("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ {header} @@\n-a\n-b\n+c\n+d\n");
            assert!(patch_names(&raw).is_none());
        }
    }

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
        assert!(html.contains("class=\"hunk\">@@"));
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
            // A rejected patch must retain the exact escaped text once,
            // without assigning visual meaning to unsupported hunk lines.
            let plain = code(&raw, false).into_string();
            assert_eq!(html.matches(plain.as_str()).count(), 1);
            for marker in ["class=\"add\"", "class=\"remove\"", "class=\"hunk\""] {
                assert!(!html.contains(marker), "{marker}");
            }
            assert!(!html.contains("diff-find"));
            assert!(html.contains("data-kind=\"diff\""));
        }
    }

    #[test]
    fn unparsed_text_preserves_escaping_and_spacing_without_diff_coloring() {
        let raw = "unsupported\n@@ malformed\n--- fake header\n+++ fake header\n+<b>&\n- \tline  ";
        let escaped =
            "unsupported\n@@ malformed\n--- fake header\n+++ fake header\n+&lt;b&gt;&amp;\n- \tline  ";
        assert!(files(raw).is_none());
        let html = render(raw).into_string();
        assert!(html.contains("Raw patch"));
        assert!(html.contains(&format!(">{escaped}</code>")));
        assert!(html.contains("data-kind=\"diff\""));
        assert!(!html.contains("<b>"));
        for marker in ["class=\"add\"", "class=\"remove\"", "class=\"hunk\""] {
            assert!(!html.contains(marker), "{marker}");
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
        assert_eq!(html.matches("data-diff-step=").count(), 4);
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
    fn bulk_buttons_only_in_the_validated_long_file_toolbar() {
        let section = |n: usize| CREATE.replace("a b/c.rs", &format!("file{n}.rs"));
        let patch = |n: usize| (0..n).map(section).collect::<String>();
        let controls = concat!(
            r#"<button type="button" data-diff-step="expand">Expand visible files</button>"#,
            r#"<button type="button" data-diff-step="collapse">Collapse visible files</button>"#
        );
        for n in [FIND_FILES, MAX_FILES] {
            let html = render(&patch(n)).into_string();
            let nav = html.split_once(r#"aria-label="Reported diff files">"#).unwrap().1;
            assert!(nav.split_once("</div>").unwrap().0.ends_with(controls));
            assert_eq!(html.matches(controls).count(), 1);
        }
        for body in [
            patch(1),
            patch(FIND_FILES - 1),
            patch(MAX_FILES + 1),
            format!("{}[truncated]", patch(FIND_FILES)),
        ] {
            assert!(!render(&body).into_string().contains("data-diff-step="));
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

    #[test]
    // Keep the historical test identity. The existing field and navigation
    // keys are unchanged, alongside the two new native bulk controls.
    fn long_diff_search_describes_existing_keys_without_changing_controls() {
        let section = |n: usize| CREATE.replace("a b/c.rs", &format!("file {n}.rs"));
        let short = (0..FIND_FILES - 1).map(section).collect::<String>();
        let patch = format!("{short}{}", section(FIND_FILES - 1));
        let html = render(&patch).into_string();
        let input = html.split_once("<input ").unwrap().1.split_once('>').unwrap().0;
        assert!(input.contains("aria-label=\"Find a file in this diff\""));
        assert!(input.contains(
            "aria-description=\"With focus in this search field and at least one visible match, Down Arrow focuses the first matching file and Up Arrow the last. Enter opens the first and Shift+Enter the last. While this field is focused, Escape clears a nonempty search even if no files match.\""
        ));
        assert_eq!(html.matches("aria-description=").count(), 1);
        assert!(html.contains("<kbd>↑ ↓ · Enter</kbd>"));
        assert_eq!(html.matches("data-diff-step=").count(), 4);
        assert!(!render(&short).into_string().contains("aria-description="));
        assert!(!render("unsupported\n@@ malformed")
            .into_string()
            .contains("aria-description="));
    }
}
