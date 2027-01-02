use crate::*;
use serde::Deserialize;

pub const MAX_LINE_BYTES: usize = 64 * 1024;
pub const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_DIAGNOSTICS: usize = 128;
const MAX_ROWS: usize = 4096;
const MAX_SPANS: usize = 32;
const MAX_COORDINATE: u32 = 1_000_000;

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum Wire {
    CompilerMessage {
        manifest_path: String,
        message: WireDiagnostic,
    },
    BuildFinished {
        success: bool,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct WireDiagnostic {
    level: String,
    code: Option<WireCode>,
    #[serde(default)]
    spans: Vec<WireSpan>,
}

#[derive(Deserialize)]
struct WireCode {
    code: String,
}

#[derive(Deserialize)]
struct WireSpan {
    file_name: String,
    is_primary: bool,
    line_start: u32,
    column_start: u32,
    line_end: u32,
    column_end: u32,
}

impl WireSpan {
    fn project(self, manifest: &SourceManifest<'_>) -> Option<SourceSpan> {
        let coord = |n| {
            if n <= MAX_COORDINATE {
                NonZeroU32::new(n)
            } else {
                None
            }
        };
        let file_id = manifest.file_id(&self.file_name)?;
        if (self.line_end, self.column_end) < (self.line_start, self.column_start) {
            return None;
        }
        Some(SourceSpan {
            file_id,
            line_start: coord(self.line_start)?,
            column_start: coord(self.column_start)?,
            line_end: coord(self.line_end)?,
            column_end: coord(self.column_end)?,
        })
    }
}

/// Accept only the dedicated stdout pipe of the host-managed registered Cargo
/// command. Do not pass a merged PTY, stderr, browser console, or text pasted
/// by a user. Unknown fields, code snippets, paths, rendered output, child
/// diagnostics and artifact filenames are not projected into the receipt.
pub struct Collector<'a> {
    binding: RunBinding,
    manifest: SourceManifest<'a>,
    buffer: Vec<u8>,
    discard: bool,
    total: usize,
    rows: usize,
    build: BuildOutcome,
    diagnostics: Vec<Diagnostic>,
    quality: StreamQuality,
}

impl<'a> Collector<'a> {
    pub fn new(binding: RunBinding, manifest: SourceManifest<'a>) -> Result<Self, Error> {
        if !matches!(binding.command, Command::Cargo { .. }) {
            return Err(Error::Command);
        }
        Ok(Self {
            binding,
            manifest,
            buffer: Vec::with_capacity(4096),
            discard: false,
            total: 0,
            rows: 0,
            build: BuildOutcome::NotObserved,
            diagnostics: Vec::new(),
            quality: StreamQuality::default(),
        })
    }

    /// Chunks can end anywhere, including inside a UTF-8 sequence, CRLF or
    /// JSON escape. Discard an oversized record until newline, retaining no
    /// suffix that could masquerade as a second JSON record.
    pub fn ingest_stdout(&mut self, chunk: &[u8]) {
        if self.quality.stream_limited {
            return;
        }
        for &byte in chunk {
            if self.total == MAX_STREAM_BYTES || self.rows == MAX_ROWS {
                self.quality.stream_limited = true;
                self.buffer.clear();
                break;
            }
            self.total += 1;
            match byte {
                b'\n' => {
                    self.rows += 1;
                    if !self.discard {
                        let mut line = std::mem::take(&mut self.buffer);
                        self.ingest_row(line.strip_suffix(b"\r").unwrap_or(&line));
                        line.clear();
                        self.buffer = line;
                    }
                    self.discard = false;
                }
                _ if self.discard => {}
                _ if self.buffer.len() == MAX_LINE_BYTES => {
                    // Most plain output is informational, but partially
                    // observed compiler output cannot certify a clean run.
                    if self.build == BuildOutcome::NotObserved {
                        self.quality.oversized_rows += 1;
                    }
                    self.buffer.clear();
                    self.discard = true;
                }
                _ => self.buffer.push(byte),
            }
        }
    }

    fn ingest_row(&mut self, line: &[u8]) {
        if !line.starts_with(b"{") {
            self.quality.ignored_rows += 1;
            return;
        }
        match serde_json::from_slice::<Wire>(line) {
            Ok(Wire::BuildFinished { success }) => {
                self.build = if self.build != BuildOutcome::NotObserved {
                    BuildOutcome::Inconsistent
                } else if success {
                    BuildOutcome::Passed
                } else {
                    BuildOutcome::Failed
                };
            }
            Ok(Wire::CompilerMessage {
                manifest_path,
                message,
            }) if self.build == BuildOutcome::NotObserved
                && manifest_path == self.manifest.manifest =>
            {
                self.project(message)
            }
            Ok(_) => self.quality.ignored_rows += 1,
            Err(_) if self.build == BuildOutcome::NotObserved => self.quality.malformed_rows += 1,
            Err(_) => self.quality.ignored_rows += 1,
        }
    }

    fn project(&mut self, message: WireDiagnostic) {
        let severity = match message.level.as_str() {
            "error" => Severity::Error,
            "warning" => Severity::Warning,
            _ => {
                self.quality.ignored_rows += 1;
                return;
            }
        };
        let code = message
            .code
            .and_then(|code| CompilerCode::parse(&code.code));
        let location = if message.spans.len() <= MAX_SPANS {
            let mut primary = message.spans.into_iter().filter(|span| span.is_primary);
            let only = primary.next().filter(|_| primary.next().is_none());
            only.and_then(|span| span.project(&self.manifest))
        } else {
            None
        };
        let item = Diagnostic {
            severity,
            code,
            location,
        };
        if self.diagnostics.contains(&item) {
            return;
        }
        if self.diagnostics.len() == MAX_DIAGNOSTICS {
            self.quality.diagnostics_omitted += 1;
            return;
        }
        self.diagnostics.push(item);
    }

    pub fn finish(mut self, status: WaitStatus) -> RunReceipt {
        if self.buffer.starts_with(b"{") {
            if self.build == BuildOutcome::NotObserved {
                // EOF cannot establish a first build marker without its frame.
                self.quality.unterminated_record = true;
            } else if matches!(
                serde_json::from_slice::<Wire>(&self.buffer),
                Ok(Wire::BuildFinished { .. })
            ) {
                // A complete second marker is ambiguous even without LF.
                // Do not project any other post-build stdout tail as a record.
                self.build = BuildOutcome::Inconsistent;
                self.quality.unterminated_record = true;
            }
        }
        let complete = !self.quality.stream_limited
            && !self.quality.unterminated_record
            && self.quality.malformed_rows == 0
            && self.quality.oversized_rows == 0;
        let outcome = match (self.build, status, complete) {
            (_, WaitStatus::Cancelled | WaitStatus::TimedOut, _) => RunOutcome::Interrupted,
            (BuildOutcome::Passed, WaitStatus::Exited(0), true) => RunOutcome::Succeeded,
            (BuildOutcome::Failed, WaitStatus::Exited(n), true) if n != 0 => {
                RunOutcome::CompileFailure
            }
            (BuildOutcome::Passed, WaitStatus::Exited(n), true) if n != 0 => {
                RunOutcome::PostBuildFailure
            }
            (BuildOutcome::Passed, WaitStatus::Signaled(_), true) => RunOutcome::PostBuildFailure,
            _ => RunOutcome::Incomplete,
        };
        RunReceipt {
            schema_version: 1,
            binding: self.binding,
            build: self.build,
            outcome,
            status,
            diagnostics: self.diagnostics,
            quality: self.quality,
        }
    }
}
