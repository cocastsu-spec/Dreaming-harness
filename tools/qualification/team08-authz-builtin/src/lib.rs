//! Bounded UTF-8 selection from a *previously admitted* stream. No path opening,
//! scope authorization, provider integration, command execution, or callbacks.

use std::io::{self, BufRead};

const MAX_START: usize = 16_384;
const MAX_LINES: usize = 256;
const MAX_RESULT_BYTES: usize = 64 * 1024;
const MAX_SCAN_BYTES: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct TextRange {
    /// One-based first requested line.
    pub start_line: usize,
    /// Exact selected bytes as UTF-8, including original LF/CRLF.
    pub text: String,
    pub lines: usize,
    /// True only when EOF was actually observed before filling the request.
    pub ended_before_count: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    InvalidRange,
    StartPastEnd,
    ScanLimit,
    OutputLimit,
    InvalidUtf8,
    /// Only the I/O kind, not a path or host-specific error detail.
    Io(io::ErrorKind),
}

/// Read up to `count` complete lines starting at `start_line` of the supplied
/// stream. Treat LF as the line separator and preserve all bytes, including CR.
/// A terminal LF does not manufacture an extra line; a final nonempty line need
/// not end in LF. Selection errors expose no partial output. A buffered reader
/// may read ahead; the caller owns buffering, stream admission, deadlines and
/// permissions (including any recheck before the result is disclosed).
pub fn read_text_range(
    mut reader: impl BufRead,
    start_line: usize,
    count: usize,
) -> Result<TextRange, ReadError> {
    if !(1..=MAX_START).contains(&start_line) || !(1..=MAX_LINES).contains(&count) {
        return Err(ReadError::InvalidRange);
    }

    let mut selected = Vec::new();
    let mut line = 1;
    let mut lines = 0;
    let mut scanned = 0;
    let mut line_has_bytes = false;

    let ended_before_count = loop {
        if scanned == MAX_SCAN_BYTES {
            return Err(ReadError::ScanLimit);
        }
        let bytes = reader.fill_buf().map_err(|err| ReadError::Io(err.kind()))?;
        if bytes.is_empty() {
            if line >= start_line && line_has_bytes {
                lines += 1;
            }
            break lines < count;
        }
        let window = &bytes[..bytes.len().min(MAX_SCAN_BYTES - scanned)];
        let newline = window.iter().position(|&byte| byte == b'\n');
        let size = newline.map_or(window.len(), |at| at + 1);
        if line >= start_line {
            if size > MAX_RESULT_BYTES - selected.len() {
                return Err(ReadError::OutputLimit);
            }
            selected.extend_from_slice(&window[..size]);
        }
        reader.consume(size);
        scanned += size;
        line_has_bytes = true;
        if newline.is_some() {
            if line >= start_line {
                lines += 1;
                if lines == count {
                    break false;
                }
            }
            line += 1;
            line_has_bytes = false;
        }
    };

    if lines == 0 {
        return Err(ReadError::StartPastEnd);
    }
    let text = String::from_utf8(selected).map_err(|_| ReadError::InvalidUtf8)?;
    Ok(TextRange { start_line, text, lines, ended_before_count })
}
