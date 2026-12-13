# Offline compatibility archive (not live import)

The `dreaming-archive` utility reads a **standalone, already exported** T3 SQLite
snapshot, never an application root. Do not rename a live database. Generate
and verify the offline snapshot using the source application's backup process.
The original export and target must be in separate, private locations under
your control. Do not send the archive to a provider or serve it over HTTP.

Use the SHA-256 from the independently verified export, not a value recovered
from a suspect backup. Use a new output directory each time.

```sh
cargo build --locked -p dreaming-store --bin dreaming-archive
target/debug/dreaming-archive migrate /private/input/t3.snapshot.sqlite3 /private/output/archive SHA256 PROJECT OWNER
target/debug/dreaming-archive rollback /private/output/archive /private/restore/restored.snapshot.sqlite3 SHA256
```

The owner-filtered history index reads the SLP tables from migrations 120
and 122. It records objective, status, revision, generation, task attempts,
review decision rows and accepted attempts. Counts are absent, not zero,
without the review table. An unfinished mission is flagged for explicit
reconciliation. The separate backup contains **every** byte, not just the
selected owner's records: it can contain sensitive material from other projects.
Neither the mutable index nor an old grant or receipt authorizes execution.
An archive cannot be used as the Rust host's runtime data directory.

Only a completed archive can restore, and only to a new file. A failed operation
may leave a partial private output; quarantine it and choose a new destination.
The tool never switches an installed app or edits the source. Verify the new
snapshot independently before using the source app's normal restore process.
The archive is a compatibility step, not evidence of production cutover,
automatic conversion of every provider binding, or recovery of dirty worktrees.

WAL-header exports must already be standalone, without journals or sidecars.
Indexing opens a separate disposable copy in the new private directory.
Allow space for both that copy and the sealed original. The raw mission status
and presence of a completion record are distinct. Decision and acceptance
rows are not consumed review rounds: the latter come from migration 134's
lineage table and remain unknown for older snapshots. No archived flag can
prove operating-system processes have stopped or approve new work. Restore
publishes verified bytes with no overwrite only after checking for sidecars.
