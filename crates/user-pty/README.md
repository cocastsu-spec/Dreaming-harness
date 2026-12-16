# User PTY core

A standalone Linux PTY data plane on the local computer. The trusted native
host supplies an approved executable, exact argv, cwd, environment and grant;
this crate does not authorize programs, provide a shell endpoint, talk to a
browser, render a terminal, or change provider transport.

The child receives an actual controlling PTY on all three standard
descriptors. The host has one nonblocking master, receives raw interleaved
stdout/stderr bytes and can resize, supply bounded input, drain and cancel.
Timeouts are explicit; input receipts report kernel acceptance only.
A successful complete transcript needs kernel EOF, observed child status,
and zero discarded bytes. The crate does not persist transcripts.

On Linux x86_64 with devpts and close_range(CLOEXEC) available:

    cargo test --locked --manifest-path crates/user-pty/Cargo.toml

Tests use a local synthetic fixed fixture and exercise isatty, foreground
group ownership, SIGWINCH/dimensions, byte input, trailing stderr, exit
status, timeout, truncation and cancellation. Windows and macOS are not
implemented or tested. Linux process cleanup covers the original owned
group, not detached jobs; supporting arbitrary detached descendants would
need a separately verified isolation mechanism. The worker must not share
its child with a competing SIGCHLD reaper. This PTY is not an OS sandbox.

## Design references, no copied implementation

- WezTerm portable-pty (MIT), 5046fc225992db6ba2ef8812743fadfdfe4b184a,
  [pty/src/unix.rs](https://github.com/wezterm/wezterm/blob/5046fc225992db6ba2ef8812743fadfdfe4b184a/pty/src/unix.rs):
  controlling session, terminal size and Linux PTY EOF behavior.
- Alacritty (Apache-2.0), 0c405d53e74ace2980fc5e6c6d5b710c144bc075,
  [alacritty_terminal/src/tty/unix.rs](https://github.com/alacritty/alacritty/blob/0c405d53e74ace2980fc5e6c6d5b710c144bc075/alacritty_terminal/src/tty/unix.rs):
  nonblocking client data plane and distinct child-exit signal handling.
