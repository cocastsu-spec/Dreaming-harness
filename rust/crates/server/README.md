# Local Dreaming host

This opt-in Rust host does not replace the default T3 application. It creates
local planning requests; it does **not** start a model. No remote endpoint,
account, conversation history, or quota source is implied by a successful launch.

1. In the Rust workspace use stable Rust with wasm32-unknown-unknown, and
   wasm-bindgen-cli 0.2.130 on PATH. Run `sh ui/build.sh` then
   `cargo build --locked -p dreaming-server`.
2. Choose a private data directory outside the project, preferably a new child
   of a private, empty application folder. Never use T3 userdata. Use the local
   project as the second argument and the trusted output of the build above
   as the third. All paths should be absolute.
3. Run `target/debug/dreaming-server DATA PROJECT DIST` in a private terminal
   or trusted parent pipe. The first line contains the loopback URL and a
   one-use pairing code. Never log, share or put this code in a URL. Open the
   URL and paste the code into the pairing field within ten minutes. The
   session lasts up to eight hours, ends at server restart, and does not
   authorize any provider, remote device or shell command. Use a trusted host
   and browser profile; do not run untrusted localhost servers alongside it.
4. Select Local planning, enter the objective and start. Wait for the server
   to show Planning, then Stop. Stop cancels unclaimed planning intents
   atomically. Exit the owning process with Ctrl+C and relaunch with the same
   paths to confirm history and generations survive a fresh pairing.

The owner command path checks the exact project and request identity before a
single SQLite mutation. Stop compares mission revision and generation, not the
workspace revision. A duplicate command reads back the latest projection.
No raw agent actions, completion receipts or grants can be submitted through
this API. Profile editing uses the SLP owner-payload contract. Only an eligible
planning profile may start here; native admission is separate.
