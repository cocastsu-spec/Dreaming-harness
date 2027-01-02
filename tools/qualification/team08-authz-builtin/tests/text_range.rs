use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use team08_authz_builtin::{read_text_range, ReadError, TextRange};

#[test]
fn real_disposable_file_line_three_count_two() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "team08-text-fixture-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).expect("create new synthetic test directory");
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Remove(dir.clone());
    let fixture = dir.join("only-test-data.txt");
    let contents = "one\ntwo\nba — 三\r\nbốn\nfive\n";
    fs::write(&fixture, contents).unwrap();
    let reader = BufReader::with_capacity(2, File::open(&fixture).unwrap());
    assert_eq!(read_text_range(reader, 3, 2), Ok(TextRange {
        start_line: 3,
        text: "ba — 三\r\nbốn\n".into(),
        lines: 2,
        ended_before_count: false,
    }));
    assert_eq!(fs::read_to_string(&fixture).unwrap(), contents);
    assert_eq!(File::open(dir.join("missing.txt")).unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn terminal_lf_does_not_add_empty_line_and_unterminated_line_counts() {
    assert_eq!(read_text_range(Cursor::new(b"a\n"), 2, 1), Err(ReadError::StartPastEnd));
    let range = read_text_range(Cursor::new(b"a\n\nlast"), 2, 5).unwrap();
    assert_eq!((range.text.as_str(), range.lines, range.ended_before_count), ("\nlast", 2, true));
}

#[test]
fn rejects_oversize_invalid_utf8_and_invalid_range_without_partial_text() {
    let mut line = vec![b'a'; 65_536];
    line.push(b'\n');
    assert_eq!(read_text_range(Cursor::new(line), 1, 1), Err(ReadError::OutputLimit));
    assert_eq!(read_text_range(Cursor::new(b"first\n\xff\n"), 1, 2), Err(ReadError::InvalidUtf8));
    assert_eq!(read_text_range(Cursor::new(b"a"), 0, 1), Err(ReadError::InvalidRange));
    assert_eq!(read_text_range(Cursor::new(b"a"), 1, 257), Err(ReadError::InvalidRange));
}

#[test]
fn scanning_to_late_lines_stops_at_fixed_total_budget() {
    let bytes = vec![b'a'; 1_048_577];
    let mut input = Cursor::new(bytes);
    assert_eq!(read_text_range(&mut input, 2, 1), Err(ReadError::ScanLimit));
    assert_eq!(input.position(), 1_048_576);
}

#[test]
fn io_receipt_does_not_include_source_error_text_or_partial_content() {
    struct Fault;
    impl Read for Fault {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "fixture diagnostic only"))
        }
    }
    let reader = Cursor::new(b"safe\n").chain(Fault);
    assert_eq!(read_text_range(BufReader::new(reader), 1, 2), Err(ReadError::Io(io::ErrorKind::PermissionDenied)));
}
