//! A fixed model-like peer for the test-only portable loop, not inference,
//! a provider, a tool executor or an MCP server. No files, network, prompts,
//! credentials or caller-selected resources: just literal bounded stdio.
use std::io::{self, Read, Write};

const BASE: u64 = 41;
const CALLS_A: &[u8] = br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":3,"length":3}},{"id":"7","tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":3}}]}"#;
const RESULT_A: &[u8] = br#"[{"id":7,"ordinal":0,"status":"completed","bytes":[100,101,102]},{"id":"7","ordinal":1,"status":"completed","bytes":[97,98,99]}]"#;
const CALLS_B: &[u8] = br#"{"calls":[{"id":8,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":1,"length":3}}]}"#;
const RESULT_B: &[u8] = br#"[{"id":8,"ordinal":0,"status":"completed","bytes":[98,99,100]}]"#;
const STOP_READY: &[u8] = b"stop-before-end\n";
const DONE: &[u8] = b"peer-readback-done\n";
const LOST: &[u8] = b"full-text-without-end\n";
const TEXT: &[u8] = b"two exact stdio batches";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "fixed model stdio fixture")
}

// Independent literal peer, deliberately not the host frame implementation or
// receipt decoder. Exactly the expected header/body, no normalization.
fn expect(input: &mut impl Read, kind: u8, nonce: u64, body: &[u8]) -> io::Result<()> {
    let mut h = [0; 13];
    input.read_exact(&mut h)?;
    if h[0] != kind || h[1..9] != nonce.to_be_bytes() || body.len() > 4096
        || h[9..13] != (body.len() as u32).to_be_bytes()
    {
        return Err(invalid());
    }
    let mut raw = [0; 4096];
    input.read_exact(&mut raw[..body.len()])?;
    if &raw[..body.len()] != body { return Err(invalid()); }
    Ok(())
}

fn send(output: &mut impl Write, kind: u8, nonce: u64, body: &[u8]) -> io::Result<()> {
    if body.len() > 32 * 1024 { return Err(invalid()); }
    output.write_all(&[kind])?;
    output.write_all(&nonce.to_be_bytes())?;
    output.write_all(&(body.len() as u32).to_be_bytes())?;
    output.write_all(body)?;
    output.flush()
}

fn witness(side: &mut impl Write, marker: &[u8]) -> io::Result<()> {
    side.write_all(marker)?;
    side.flush()
}

fn no_more_input(input: &mut impl Read) -> io::Result<()> {
    let mut byte = [0];
    if input.read(&mut byte)? != 0 { return Err(invalid()); }
    Ok(())
}

fn scripted(mode: &str, input: &mut impl Read, output: &mut impl Write, side: &mut impl Write)
    -> io::Result<()>
{
    // REQUEST/CALLS/END/RESULT/TEXT are the fixture protocol only.
    expect(input, 1, BASE, &[])?;
    send(output, 2, BASE, CALLS_A)?;
    send(output, 3, BASE, &[])?;
    expect(input, 4, BASE, RESULT_A)?;
    expect(input, 3, BASE, &[])?;
    expect(input, 1, BASE + 1, &[])?;

    if mode == "stop" {
        // A complete frame, not a partial write. No END will be sent. The
        // fixed sideband reports the prerequisite; the test owner decides Stop.
        send(output, 2, BASE + 1, CALLS_B)?;
        witness(side, STOP_READY)?;
        no_more_input(input)?;
        return witness(side, DONE);
    }
    if mode == "lost" {
        // Complete text body, no END: the next reply is not definitive.
        send(output, 5, BASE + 1, b"not a terminal response")?;
        return witness(side, LOST);
    }

    send(output, 2, BASE + 1, CALLS_B)?;
    send(output, 3, BASE + 1, &[])?;
    expect(input, 4, BASE + 1, RESULT_B)?;
    expect(input, 3, BASE + 1, &[])?;
    expect(input, 1, BASE + 2, &[])?;
    send(output, 5, BASE + 2, TEXT)?;
    send(output, 3, BASE + 2, &[])?;
    if mode == "extra" {
        output.write_all(b"!")?;
        output.flush()?;
    }
    no_more_input(input)?;
    witness(side, DONE)
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(mode) = args.next() else { return std::process::ExitCode::FAILURE; };
    let Some(mode) = mode.to_str() else { return std::process::ExitCode::FAILURE; };
    if args.next().is_some() || !matches!(mode, "good" | "stop" | "lost" | "extra") {
        return std::process::ExitCode::FAILURE;
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut side = io::stderr().lock();
    if scripted(mode, &mut input, &mut output, &mut side).is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
