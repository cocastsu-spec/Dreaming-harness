//! Bounded, source-local Rust structural lexical hints. This is not a parser,
//! name resolver, dependency graph or permission to open/import another file.
use std::ops::Range;

const MAX_BYTES: usize = 64 * 1024;
const MAX_TOKENS: usize = 8192;
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HintKind {
    Function,
    Struct,
    Enum,
    Trait,
    Module,
    Import,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct LexicalHint<'a> {
    pub(crate) kind: HintKind,
    /// Exact spelling, including a raw prefix or the separators of an import.
    pub(crate) spelling: &'a str,
    pub(crate) name: Range<usize>,
    pub(crate) item: Range<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refused {
    TooLarge,
    TooComplex,
    Incomplete,
    Unsupported,
}

struct Token {
    span: Range<usize>,
    close: Option<usize>,
}

fn ident_start(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic()
}

fn ident_more(b: u8) -> bool {
    ident_start(b) || b.is_ascii_digit()
}

fn quoted(bytes: &[u8], mut i: usize) -> Result<usize, Refused> {
    while let Some(&b) = bytes.get(i) {
        match b {
            b'"' => return Ok(i + 1),
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    Err(Refused::Incomplete)
}

fn literal(bytes: &[u8], start: usize) -> Result<Option<usize>, Refused> {
    let suffix = &bytes[start..];
    if suffix.starts_with(b"\"") {
        return quoted(bytes, start + 1).map(Some);
    }
    if suffix.starts_with(b"b\"") || suffix.starts_with(b"c\"") {
        return quoted(bytes, start + 2).map(Some);
    }
    let prefix = if suffix.starts_with(b"br") || suffix.starts_with(b"cr") {
        2
    } else if suffix.starts_with(b"r") {
        1
    } else {
        return Ok(None);
    };
    let n = suffix[prefix..].iter().take_while(|&&b| b == b'#').count();
    let quote = prefix + n;
    if suffix.get(quote) != Some(&b'"') {
        return Ok(None);
    }
    if n > 255 {
        return Err(Refused::Unsupported);
    }
    let delimiter = &suffix[prefix..quote];
    for i in quote + 1..suffix.len() {
        if suffix[i] == b'"' && suffix[i + 1..].starts_with(delimiter) {
            return Ok(Some(start + i + 1 + n));
        }
    }
    Err(Refused::Incomplete)
}

fn lex(source: &str) -> Result<Vec<Token>, Refused> {
    let bytes = source.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut groups = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let suffix = &bytes[i..];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if suffix.starts_with(b"//") {
            i += suffix
                .iter()
                .position(|&b| b == b'\n')
                .unwrap_or(suffix.len());
            continue;
        }
        if suffix.starts_with(b"/*") {
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                match bytes.get(i..i + 2) {
                    Some(b"/*") => {
                        if depth == MAX_DEPTH {
                            return Err(Refused::TooComplex);
                        }
                        depth += 1;
                        i += 2;
                    }
                    Some(b"*/") => {
                        depth -= 1;
                        i += 2;
                    }
                    Some(_) => i += 1,
                    None => return Err(Refused::Incomplete),
                }
            }
            continue;
        }
        if out.len() == MAX_TOKENS {
            return Err(Refused::TooComplex);
        }
        let start = i;
        if let Some(end) = literal(bytes, i)? {
            i = end;
        } else if ident_start(b) || b.is_ascii_digit() {
            i += if suffix.starts_with(b"r#") && suffix.get(2).is_some_and(|b| ident_start(*b)) {
                3
            } else {
                1
            };
            while bytes.get(i).is_some_and(|b| ident_more(*b)) {
                i += 1;
            }
        } else {
            match b {
                b'(' | b'[' | b'{' => {
                    if groups.len() == MAX_DEPTH {
                        return Err(Refused::TooComplex);
                    }
                    groups.push((out.len(), b));
                }
                b')' | b']' | b'}' => {
                    let open = match b {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    match groups.pop() {
                        Some((index, kind)) if kind == open => out[index].close = Some(out.len()),
                        _ => return Err(Refused::Unsupported),
                    }
                }
                // Apostrophes (lifetimes/character literals) and non-ASCII
                // characters in code exceed this reviewed token subset.
                b':' | b'-' | b'>' | b'<' | b';' | b',' | b'.' | b'=' | b'!' | b'*' | b'+'
                | b'%' | b'&' | b'|' | b'/' | b'?' | b'#' | b'@' | b'^' | b'~' | b'$' => {}
                _ => return Err(Refused::Unsupported),
            }
            i += if suffix.starts_with(b"::") || suffix.starts_with(b"->") {
                2
            } else {
                1
            };
        }
        out.push(Token {
            span: start..i,
            close: None,
        });
    }
    if groups.is_empty() {
        Ok(out)
    } else {
        Err(Refused::Incomplete)
    }
}

fn name(word: &str) -> bool {
    let raw = word.strip_prefix("r#");
    let spelling = raw.unwrap_or(word);
    spelling.as_bytes().first().is_some_and(|b| ident_start(*b))
        && spelling.bytes().all(ident_more)
        && !matches!(spelling, "_" | "crate" | "self" | "Self" | "super")
        && (raw.is_some()
            || !matches!(
                spelling,
                "as" | "async"
                    | "await"
                    | "break"
                    | "const"
                    | "continue"
                    | "dyn"
                    | "else"
                    | "enum"
                    | "extern"
                    | "false"
                    | "fn"
                    | "for"
                    | "if"
                    | "impl"
                    | "in"
                    | "let"
                    | "loop"
                    | "match"
                    | "mod"
                    | "move"
                    | "mut"
                    | "pub"
                    | "ref"
                    | "return"
                    | "static"
                    | "struct"
                    | "trait"
                    | "true"
                    | "type"
                    | "unsafe"
                    | "use"
                    | "where"
                    | "while"
                    | "abstract"
                    | "become"
                    | "box"
                    | "do"
                    | "final"
                    | "gen"
                    | "macro"
                    | "override"
                    | "priv"
                    | "try"
                    | "typeof"
                    | "unsized"
                    | "virtual"
                    | "yield"
            ))
}

/// Recognize supported file-root item shapes. Bodies and balanced parameter
/// groups are opaque: acceptance says nothing about valid Rust or active cfgs.
/// No partial hints are returned on refusal; callers can fall back to text.
pub(crate) fn rust_hints(source: &str) -> Result<Vec<LexicalHint<'_>>, Refused> {
    if source.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    if source.contains('\0') {
        return Err(Refused::Unsupported);
    }
    let tokens = lex(source)?;
    let at = |i: usize| tokens.get(i).map(|t| &source[t.span.clone()]);
    let need = |i: usize| at(i).ok_or(Refused::Incomplete);
    let require = |i: usize, wanted| match need(i)? {
        got if got == wanted => Ok(()),
        _ => Err(Refused::Unsupported),
    };
    let group = |i: usize, open| {
        require(i, open)?;
        tokens[i]
            .close
            .map(|end| end + 1)
            .ok_or(Refused::Incomplete)
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let first = i;
        while at(i) == Some("#") {
            i = group(i + 1, "[")?;
        }
        if at(i) == Some("pub") {
            i += 1;
            if at(i) == Some("(") {
                if !matches!(need(i + 1)?, "crate" | "self" | "super") {
                    return Err(Refused::Unsupported);
                }
                require(i + 2, ")")?;
                i += 3;
            }
        }
        let modifier = i;
        if at(i) == Some("async") {
            i += 1;
        }
        if at(i) == Some("unsafe") {
            i += 1;
        }
        let keyword = need(i)?;
        if i != modifier && keyword != "fn" {
            return Err(Refused::Unsupported);
        }
        let kind = match keyword {
            "fn" => HintKind::Function,
            "struct" => HintKind::Struct,
            "enum" => HintKind::Enum,
            "trait" => HintKind::Trait,
            "mod" => HintKind::Module,
            "use" => HintKind::Import,
            _ => return Err(Refused::Unsupported),
        };
        i += 1;
        let start = i;
        if kind == HintKind::Import {
            let mut segment = need(i)?;
            if !(name(segment) || matches!(segment, "crate" | "self" | "super" | "Self")) {
                return Err(Refused::Unsupported);
            }
            i += 1;
            while at(i) == Some("::") {
                segment = need(i + 1)?;
                if !(name(segment) || matches!(segment, "self" | "super" | "Self")) {
                    return Err(Refused::Unsupported);
                }
                i += 2;
            }
        } else {
            if !name(need(i)?) {
                return Err(Refused::Unsupported);
            }
            i += 1;
        }
        let hit = tokens[start].span.start..tokens[i - 1].span.end;
        i = match kind {
            HintKind::Function => {
                let mut end = group(i, "(")?;
                if at(end) == Some("->") {
                    let ty = need(end + 1)?;
                    if !name(ty) && ty != "Self" {
                        return Err(Refused::Unsupported);
                    }
                    end += 2;
                }
                group(end, "{")?
            }
            HintKind::Struct if at(i) == Some("(") => {
                let end = group(i, "(")?;
                require(end, ";")?;
                end + 1
            }
            HintKind::Struct | HintKind::Module if at(i) == Some(";") => i + 1,
            HintKind::Import => {
                if at(i) == Some("as") {
                    if !name(need(i + 1)?) {
                        return Err(Refused::Unsupported);
                    }
                    i += 2;
                }
                require(i, ";")?;
                i + 1
            }
            _ => group(i, "{")?,
        };
        out.push(LexicalHint {
            kind,
            spelling: &source[hit.clone()],
            name: hit,
            item: tokens[first].span.start..tokens[i - 1].span.end,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_exact_multiline_and_raw_names_and_import_spelling_without_edges() {
        let src = "#[cfg(feature = \"旗\")]\r\npub(crate) async fn\r\n r#type() {}\r\nuse crate :: api as alias;";
        let got = rust_hints(src).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].kind, got[0].spelling),
            (HintKind::Function, "r#type")
        );
        assert_eq!(
            (got[1].kind, got[1].spelling),
            (HintKind::Import, "crate :: api")
        );
        for row in &got {
            assert_eq!(&src[row.name.clone()], row.spelling);
            assert!(row.item.start <= row.name.start && row.name.end <= row.item.end);
        }
        assert_eq!(&src[got[1].item.clone()], "use crate :: api as alias;");
    }

    #[test]
    fn only_file_root_items_not_comment_strings_module_contents_or_opaque_bodies() {
        let src = r###"
            // fn line_decoy() {}
            /* fn comment_decoy() {} /* nested */ still hidden fn decoy() {} */
            fn real() {
                let _a = "escaped \" } fn literal_decoy() {}";
                let _b = r##"closing "} fn raw_decoy() {} # "##;
                let _c = br#" } fn bytes_decoy() {} "#;
                let _d = cr#" } fn c_decoy() {} "#;
                fn nested() {}
            }
            mod shell { fn other() {} }
            struct End;
        "###;
        let all = rust_hints(src).unwrap();
        assert_eq!(
            all.iter().map(|h| h.spelling).collect::<Vec<_>>(),
            ["real", "shell", "End"]
        );
    }

    #[test]
    fn rejects_whole_input_on_incomplete_or_unsupported_items() {
        for text in [
            "fn ok() {} /* unfinished",
            "fn ok() {} fn broken(",
            "fn ok() {} use crate::",
            "fn ok() {} fn missing_body()",
            "fn ok() { let x = r#\"abc\"; }",
        ] {
            assert_eq!(rust_hints(text), Err(Refused::Incomplete), "{text}");
        }
        for text in [
            "fn ok() {} use crate::{x,y};",
            "fn ok() {} macro_rules! opaque { () => {} }",
            "fn ok() {} fn generic<T>() {}",
            "fn ok() {} fn chr() { let c = 'x'; }",
            "fn ok() {} fn naïve() {}",
            "fn ok() {} fn bad() { ]",
            "fn ok() {} fn fn() {}",
        ] {
            assert_eq!(rust_hints(text), Err(Refused::Unsupported), "{text}");
        }
    }

    #[test]
    fn rebuild_derives_fresh_spans_on_same_shape_identifier_change() {
        let old = "fn old() {}";
        let new = "fn new() {}";
        let before = rust_hints(old).unwrap();
        let after = rust_hints(new).unwrap();
        assert_eq!(before[0].name, after[0].name);
        assert_eq!((before[0].spelling, after[0].spelling), ("old", "new"));
    }

    #[test]
    fn bounds_bytes_tokens_and_both_depth_stacks() {
        assert_eq!(
            rust_hints(&" ".repeat(MAX_BYTES + 1)),
            Err(Refused::TooLarge)
        );
        assert_eq!(
            rust_hints(&"+ ".repeat(MAX_TOKENS + 1)),
            Err(Refused::TooComplex)
        );
        assert_eq!(
            rust_hints(&"(".repeat(MAX_DEPTH + 1)),
            Err(Refused::TooComplex)
        );
        assert_eq!(
            rust_hints(&("/* ".repeat(MAX_DEPTH + 1))),
            Err(Refused::TooComplex)
        );
    }
}
