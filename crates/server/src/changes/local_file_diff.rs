//! Compare two caller-owned snapshots. This is not a file reader or a grant:
//! the caller must authorize and pin the row/side and obtain both byte slices.

const MAX_INPUT: usize = 64 * 1024; // per snapshot
const MAX_CELLS: usize = 256 * 1024; // u16 LCS cells, after trimming shared ends
const MAX_CHANGED: usize = 16 * 1024; // changed bytes, excluding transport overhead
const MAX_EDITS: usize = 128;

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) enum Comparison<'a> {
    Unchanged,
    Edits(Vec<Edit<'a>>),
    Binary,
    TooLarge,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) struct Edit<'a> {
    /// One-based positions, pointing to the next line on an empty side.
    pub(super) before_line: usize,
    pub(super) after_line: usize,
    pub(super) removed: &'a str,
    pub(super) added: &'a str,
}

fn boundaries(text: &str) -> Vec<usize> {
    let mut result = vec![0];
    result.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    if !text.is_empty() && !text.ends_with('\n') {
        result.push(text.len());
    }
    result
}

pub(super) fn compare<'a>(before: &'a [u8], after: &'a [u8]) -> Comparison<'a> {
    if before.len() > MAX_INPUT || after.len() > MAX_INPUT {
        return Comparison::TooLarge;
    }
    if before.contains(&0) || after.contains(&0) {
        return Comparison::Binary;
    }
    let (Ok(before), Ok(after)) = (std::str::from_utf8(before), std::str::from_utf8(after)) else {
        return Comparison::Binary;
    };
    if before == after {
        return Comparison::Unchanged;
    }

    let a = boundaries(before);
    let b = boundaries(after);
    let equal = |i, j| before[a[i]..a[i + 1]] == after[b[j]..b[j + 1]];
    let (mut n, mut m) = (a.len() - 1, b.len() - 1);
    let mut start = 0;
    while start < n && start < m && equal(start, start) {
        start += 1;
    }
    while n > start && m > start && equal(n - 1, m - 1) {
        n -= 1;
        m -= 1;
    }

    let cols = m - start + 1;
    let Some(cells) = (n - start + 1)
        .checked_mul(cols)
        .filter(|n| *n <= MAX_CELLS)
    else {
        return Comparison::TooLarge;
    };
    let cell = |i, j| (i - start) * cols + (j - start);
    let mut common = vec![0u16; cells];
    for i in (start..n).rev() {
        for j in (start..m).rev() {
            common[cell(i, j)] = if equal(i, j) {
                common[cell(i + 1, j + 1)] + 1
            } else {
                common[cell(i + 1, j)].max(common[cell(i, j + 1)])
            };
        }
    }

    let mut edits = Vec::new();
    let mut changed = 0;
    let (mut i, mut j) = (start, start);
    while i < n || j < m {
        if i < n && j < m && equal(i, j) {
            i += 1;
            j += 1;
            continue;
        }
        let (from_i, from_j) = (i, j);
        while i < n || j < m {
            if i < n && j < m && equal(i, j) {
                break;
            }
            if j == m || (i < n && common[cell(i + 1, j)] >= common[cell(i, j + 1)]) {
                i += 1;
            } else {
                j += 1;
            }
        }
        let (removed, added) = (&before[a[from_i]..a[i]], &after[b[from_j]..b[j]]);
        changed += removed.len() + added.len();
        if changed > MAX_CHANGED || edits.len() == MAX_EDITS {
            return Comparison::TooLarge;
        }
        edits.push(Edit {
            before_line: from_i + 1,
            after_line: from_j + 1,
            removed,
            added,
        });
    }
    Comparison::Edits(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_distinct_sides_and_preserves_text_bytes() {
        let head = "heading\ncommitted λ\r\nkeep\nold tail";
        let index = "heading\nstaged λ\r\nkeep\nnew tail\n";
        let file = "heading\nworking λ\r\nkeep\nnew tail\n";
        let compare_text = |a: &'static str, b: &'static str| compare(a.as_bytes(), b.as_bytes());
        assert_eq!(
            compare_text(head, index),
            Comparison::Edits(vec![
                Edit {
                    before_line: 2,
                    after_line: 2,
                    removed: "committed λ\r\n",
                    added: "staged λ\r\n"
                },
                Edit {
                    before_line: 4,
                    after_line: 4,
                    removed: "old tail",
                    added: "new tail\n"
                },
            ])
        );
        assert_eq!(
            compare_text(index, file),
            Comparison::Edits(vec![Edit {
                before_line: 2,
                after_line: 2,
                removed: "staged λ\r\n",
                added: "working λ\r\n"
            }])
        );
    }

    #[test]
    fn inserts_deletes_and_never_invents_a_final_newline() {
        assert_eq!(compare(b"", b""), Comparison::Unchanged);
        assert_eq!(compare(b"same\r\n", b"same\r\n"), Comparison::Unchanged);
        assert_eq!(
            compare(b"keep\n", b"keep\nnew"),
            Comparison::Edits(vec![Edit {
                before_line: 2,
                after_line: 2,
                removed: "",
                added: "new"
            }])
        );
        assert_eq!(
            compare(b"old\nkeep\n", b"keep\n"),
            Comparison::Edits(vec![Edit {
                before_line: 1,
                after_line: 1,
                removed: "old\n",
                added: ""
            }])
        );
        assert_eq!(
            compare(b"x", b"x\n"),
            Comparison::Edits(vec![Edit {
                before_line: 1,
                after_line: 1,
                removed: "x",
                added: "x\n"
            }])
        );
    }

    #[test]
    fn binary_and_limits_do_not_yield_unchanged_or_partial_edits() {
        assert_eq!(compare(b"\0", b"\0"), Comparison::Binary);
        assert_eq!(compare(b"plain", b"\xff"), Comparison::Binary);
        let too_big = vec![b'x'; MAX_INPUT + 1];
        assert_eq!(compare(&too_big, &too_big), Comparison::TooLarge);
        let at_limit = vec![b'x'; MAX_CHANGED];
        assert!(matches!(compare(b"", &at_limit), Comparison::Edits(_)));
        let more = vec![b'x'; MAX_CHANGED + 1];
        assert_eq!(compare(b"", &more), Comparison::TooLarge);
        assert_eq!(
            compare(&b"a\n".repeat(512), &b"b\n".repeat(512)),
            Comparison::TooLarge
        );
        let disjoint = |kind| {
            (0..=MAX_EDITS)
                .map(|i| format!("{kind}\n{i}\n"))
                .collect::<String>()
        };
        assert_eq!(
            compare(disjoint('a').as_bytes(), disjoint('b').as_bytes()),
            Comparison::TooLarge
        );
    }
}
