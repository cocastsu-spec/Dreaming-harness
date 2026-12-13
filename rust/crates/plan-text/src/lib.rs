//! Display-only parsing for proposed plans. Mirrors T3 heading/fence handling,
//! not a general Markdown parser. Never use a displayed title as an identity.

fn space(ch: char) -> bool {
    ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{0085}')
}
fn start(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 || line.contains(['\r', '\u{2028}', '\u{2029}']) {
        None
    } else {
        Some(trimmed)
    }
}
fn heading(line: &str) -> Option<&str> {
    let trimmed = start(line)?;
    let rest = trimmed.trim_start_matches('#');
    if !(1..=6).contains(&(trimmed.len() - rest.len()))
        || !rest.is_empty() && !rest.starts_with([' ', '\t'])
    {
        return None;
    }
    let end = rest.trim_end_matches([' ', '\t']);
    let no_hash = end.trim_end_matches('#');
    let text = if no_hash.ends_with([' ', '\t']) {
        no_hash
    } else {
        rest
    };
    Some(text.trim_matches(space))
}

pub fn title(plan: &str) -> Option<&str> {
    let plan = plan.strip_prefix('\u{feff}').unwrap_or(plan);
    let mut fence: Option<(char, usize)> = None;
    let mut comment = false;
    for line in plan.lines() {
        let text = start(line).unwrap_or("");
        let marker = text.chars().next().filter(|x| matches!(x, '~' | '`'));
        let info = marker.map_or(text, |m| text.trim_start_matches(m));
        let n = text.len() - info.len();
        if let Some((ch, min)) = fence {
            if marker == Some(ch) && n >= min && info.trim_matches(space).is_empty() {
                fence = None;
            }
            continue;
        }
        if comment
            || line.trim_start_matches(' ').starts_with("<!--")
                && line.len() - line.trim_start_matches(' ').len() <= 3
        {
            comment = !line.contains("-->");
            continue;
        }
        if let Some(ch) = marker.filter(|m| n >= 3 && (*m != '`' || !info.contains('`'))) {
            fence = Some((ch, n));
            continue;
        }
        if let Some(title) = heading(line).filter(|s| !s.is_empty()) {
            return Some(title);
        }
    }
    None
}

pub fn body(plan: &str) -> String {
    let plan = plan
        .strip_prefix('\u{feff}')
        .unwrap_or(plan)
        .trim_end_matches(space);
    let mut lines = plan.lines().peekable();
    let blank = |s: &&str| s.trim_matches(space).is_empty();
    while lines
        .next_if(|s| blank(s) || heading(s) == Some(""))
        .is_some()
    {}
    lines.next_if(|s| heading(s).is_some_and(|h| !h.is_empty()));
    while lines.next_if(blank).is_some() {}
    if lines
        .next_if(|s| heading(s).is_some_and(|h| h.eq_ignore_ascii_case("summary")))
        .is_some()
    {
        while lines.next_if(blank).is_some() {}
    }
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_heading_obeys_commonmark_fences_and_comments() {
        assert_eq!(
            title("~~~rust\n# example\n~~~\n <!-- one\n# two\n-->\n## Real title ###"),
            Some("Real title")
        );
        assert_eq!(title("    # nested\n###\n## 🎵 dự án"), Some("🎵 dự án"));
        assert_eq!(title("###No space\n####### not a header"), None);
        assert_eq!(title("### name#"), Some("name#"));
        assert_eq!(title("  ### title\u{2028}ignored\n# next"), Some("next"));
        assert_eq!(title("~~~~\n# inside\n~~~\n# also inside"), None);
    }

    #[test]
    fn display_body_retains_indent_and_internal_line_breaks() {
        let plan = "\u{feff}\r\n##  \r\n# Name\r\n\r\n## sUmMaRy\r\n\r\n  Text  \r\n\r\n🚀 \r\n";
        assert_eq!(title(plan), Some("Name"));
        assert_eq!(body(plan), "  Text  \n\n🚀");
        assert_eq!(
            body("  not a heading\n\n# Next"),
            "  not a heading\n\n# Next"
        );
        assert_eq!(body("# title\n\n### Summary\n"), "");
    }
}
