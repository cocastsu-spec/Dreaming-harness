# Checking an old empty Cockpit directory

**Do not run this against a live workspace.** This experimental, offline tool
is for a trusted operator on a private machine. It is not part of startup, the
browser, or the portable application. Prefer working on a verified backup.
It has been exercised with disposable Linux stores, not a real account or a
Windows desktop. It does not recover missing provider sessions or credentials.

Old versions could leave an extra `cockpit-codex` directory **inside** a
project's private data store, causing a strict reopen to fail. The new runtime
uses separate storage. Existing stores are not silently modified. A directory
that contains account state, a config, session data, nested folders, links,
unknown entries, or any other nonempty slot is **not eligible**. Stop and
preserve it for separate review. Do not remove a file, weaken permissions,
copy old provider files into a fresh CLI home or disable validation to proceed.

Databases using WAL mode are excluded, even when no sidecars are present.
A read-only connection could recreate sidecars, so the tool checks for a
standard rollback-mode database header before opening SQLite. Do not change
journal modes or remove files to make an ineligible store pass.

## Preconditions

1. Stop Dreaming, its providers, and anything else that can touch the data.
   Make an independent, private backup of the **entire** data root and its
   parent, including hidden files. Verify the backup can be restored.
2. Identify the **specific** private data directory containing the project's
   `dreaming.sqlite3` and its corresponding source project. They are different.
   Use absolute native paths, not links. The project must be at the same
   canonical location. The parent of the data directory must be private and
   under your exclusive control. The tool requires an owner-only parent on
   Linux and local private LocalAppData on Windows; it cannot certify ACLs.
3. Build the offline example in a trusted source checkout with the matching
   lockfile. These commands use a POSIX shell. The digest is a guard against
   a changed plan, **not** permission to move data. Review the locations and
   the plan with the project's owner before the move.

~~~sh
cargo build --locked --offline -p dreaming-store --example cockpit_recovery
TOOL=target/debug/examples/cockpit_recovery
"$TOOL" inspect "$DATA" "$PROJECT"
~~~

Inspection takes the existing owner lock without creating a new store. It
checks the SQLite application, schema, local owner, exact project and saved
native route pins. The command does not print the project, provider, prompt
or route IDs. Only existing, empty instance directories whose names match
recorded pins are eligible. A failed check is a stop, not a diagnosis of why
an arbitrary store cannot open. Nothing here is a security boundary against
a malicious OS user or a non-cooperating process changing files concurrently.

## Explicit change and rollback

Save the printed proof as `PROOF`. With explicit owner confirmation, invoke:

~~~sh
"$TOOL" archive "$DATA" "$PROJECT" "$PROOF"
~~~

This repeats the checks under the existing lock and performs one same-volume,
no-replace rename to a sibling named `.dreaming-empty-cockpit-$PROOF`. It
does not touch records or load old CLI state. Keep that sibling and the backup.
For an immediate rollback **before reopening or changing anything else**:

~~~sh
"$TOOL" restore "$DATA" "$PROJECT" "$PROOF"
~~~

Rollback reinstates the original **blocking** layout on purpose. A changed
store or occupied target is not overwritten. If any step fails, stop and
retain the original data, the sibling if present, and the verified backup.
After a successful archive, use a corrected build and check the saved
project and history without starting a provider. Begin a new conversation
if the old provider's session is unavailable.
