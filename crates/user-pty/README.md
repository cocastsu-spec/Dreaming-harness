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

## Host-owned worktree sessions (Linux prerequisite only)

A native host may hold one `OwnerTerminals` per authorized window. It supplies
one fixed executable and argv from immutable, host-owned installation data
outside all checkouts. Path canonicalization alone is not provenance. The host is
responsible for checking current local-user authority and each real UI action.
Preview pins a Git registration without starting anything; only the latest
choice for that window is admissible. Explicit start consumes its one-use preview and uses its physical directory
descriptor. Switch, typing and readback require the exact active session.
Window teardown, explicit revoke and project rebind close the owned processes;
the close result distinguishes confirmed exits from requested cleanup.

No Dreaming entry point currently calls this API, and it adds neither a
command endpoint nor terminal UI. Do not supply shell or agent programs.
Each I/O admission does a live Git check, so it is not a latency benchmark.
Windows needs a separate ConPTY and Job Object implementation, local gesture
and revocation wiring, and native testing. Linux fixture results do not
qualify Windows, detached jobs, or process isolation outside the original
PTY child process group.

## Design references, no copied implementation

- WezTerm portable-pty (MIT), 5046fc225992db6ba2ef8812743fadfdfe4b184a,
  [pty/src/unix.rs](https://github.com/wezterm/wezterm/blob/5046fc225992db6ba2ef8812743fadfdfe4b184a/pty/src/unix.rs):
  controlling session, terminal size and Linux PTY EOF behavior.
- Alacritty (Apache-2.0), 0c405d53e74ace2980fc5e6c6d5b710c144bc075,
  [alacritty_terminal/src/tty/unix.rs](https://github.com/alacritty/alacritty/blob/0c405d53e74ace2980fc5e6c6d5b710c144bc075/alacritty_terminal/src/tty/unix.rs):
  nonblocking client data plane and distinct child-exit signal handling.
