//! Fixed repo-owned constant MCP 2025-11-25 protocol test child, not a
//! general MCP server. No file/resource/model/credential/network/subprocess.
//! Build this separate executable for the explicit qualified native tests;
//! never install, discover or launch it from the product or registry.
use std::io::{self,BufRead,Write};
const FRAME:usize=32*1024;
const INIT:&[u8]=br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"dreaming-fixture-host","version":"1"}}}"#;
const INIT_OK:&[u8]=br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"dreaming-constant-fixture","version":"1"}}}"#;
const INITIALIZED:&[u8]=br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const LIST:&[u8]=br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
const LIST_OK:&[u8]=br#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"read_constant","description":"Return the fixed fixture constant.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}]}}"#;
const CALL:&[u8]=br#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_constant","arguments":{}}}"#;
// The actual invoked operation has no arguments or environmental input.
fn read_constant()->&'static str { "dreaming-fixture-constant" }
fn result(text:&'static str)->String {
    // Only the fixed ASCII constant above reaches this formatter.
    format!(r#"{{"jsonrpc":"2.0","id":3,"result":{{"content":[{{"type":"text","text":"{}"}}],"isError":false}}}}"#,text)
}

fn line(input:&mut impl BufRead)->io::Result<Option<Vec<u8>>> {
    let mut out=Vec::new();
    loop {
        let chunk=input.fill_buf()?;
        if chunk.is_empty() {
            return if out.is_empty(){Ok(None)}else{Err(io::ErrorKind::InvalidData.into())};
        }
        let lf=chunk.iter().position(|&b|b==b'\n');
        let used=lf.map_or(chunk.len(),|i|i+1);
        let remaining=FRAME-out.len();
        if used>remaining || lf.is_none() && used==remaining {
            return Err(io::ErrorKind::InvalidData.into());
        }
        out.extend_from_slice(&chunk[..lf.unwrap_or(used)]);
        input.consume(used);
        if lf.is_some(){return Ok(Some(out));}
    }
}
fn expect(input:&mut impl BufRead, exact:&[u8])->io::Result<bool> {
    match line(input)? {
        None=>Ok(false),
        Some(row) if row==exact=>Ok(true),
        Some(_)=>Err(io::ErrorKind::InvalidData.into()),
    }
}
fn send(output:&mut impl Write, exact:&[u8])->io::Result<()> {
    output.write_all(exact)?;
    output.write_all(b"\n")?;
    output.flush()
}
fn close_only(input:&mut impl BufRead)->io::Result<()> {
    if line(input)?.is_some() { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(())
}
fn serve(mode:&str)->io::Result<()> {
    let mut input=io::stdin().lock();
    let mut output=io::stdout().lock();
    if !expect(&mut input,INIT)? {return Ok(());}
    match mode {
        "wrong-version"=>send(&mut output,br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"dreaming-constant-fixture","version":"1"}}}"#)?,
        "duplicate-root"=>send(&mut output,br#"{"jsonrpc":"2.0","id":1,"id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"dreaming-constant-fixture","version":"1"}}}"#)?,
        "duplicate-nested"=>send(&mut output,br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{},"tools":{}},"serverInfo":{"name":"dreaming-constant-fixture","version":"1"}}}"#)?,
        "oversize"=>{output.write_all(&vec![b'x';FRAME])?;output.flush()?;},
        _=>{
            send(&mut output,INIT_OK)?;
            if !expect(&mut input,INITIALIZED)? || !expect(&mut input,LIST)? {return Ok(());}
            if mode=="extra-tool" {
                send(&mut output,br#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"read_constant","description":"Return the fixed fixture constant.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}},{"name":"other","inputSchema":{"type":"object"}}]}}"#)?;
                return close_only(&mut input);
            }
            send(&mut output,LIST_OK)?;
            // No invocation until a separate actual exact request arrives.
            if !expect(&mut input,CALL)? {return Ok(());}
            let returned=result(read_constant()); // one actual constant invocation
            match mode {
                "wrong-id"=>send(&mut output,br#"{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false}}"#)?,
                "error-flag"=>send(&mut output,br#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":true}}"#)?,
                "invalid-utf8"=>send(&mut output,b"\xff")?,
                "truncated"=>{output.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3")?;output.flush()?;return Ok(());},
                "lost"=>return Ok(()),
                "hold"=>{output.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3")?;output.flush()?;},
                "extra-frame"=>{send(&mut output,returned.as_bytes())?;send(&mut output,returned.as_bytes())?;},
                "good"=>send(&mut output,returned.as_bytes())?,
                _=>return Err(io::ErrorKind::InvalidInput.into()),
            }
        }
    }
    // Host owns lifecycle; this child never accepts a second invocation.
    close_only(&mut input)
}
fn main() {
    let mut args=std::env::args();
    let _=args.next();
    let Some(mode)=args.next() else{std::process::exit(2);};
    if args.next().is_some() || !matches!(mode.as_str(),
        "good"|"wrong-version"|"duplicate-root"|"duplicate-nested"|"extra-tool"|"oversize"|
        "wrong-id"|"error-flag"|"invalid-utf8"|"truncated"|"lost"|"hold"|"extra-frame") {
        std::process::exit(2);
    }
    if serve(&mode).is_err(){std::process::exit(2);}
}
