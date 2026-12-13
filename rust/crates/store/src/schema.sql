CREATE TABLE workspace (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  project TEXT NOT NULL,
  owner TEXT NOT NULL,
  revision INTEGER NOT NULL CHECK(revision>=0),
  state BLOB
) STRICT;
CREATE TABLE receipts (
  actor TEXT NOT NULL, request TEXT NOT NULL, digest BLOB NOT NULL,
  revision INTEGER UNIQUE NOT NULL, PRIMARY KEY(actor, request)
) STRICT;
CREATE TABLE streams (
  id TEXT PRIMARY KEY, generation INTEGER NOT NULL CHECK(generation>0)
) STRICT;
CREATE TABLE effects (
  id TEXT PRIMARY KEY,
  stream TEXT NOT NULL REFERENCES streams(id),
  generation INTEGER NOT NULL,
  kind TEXT NOT NULL,
  payload BLOB NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued','claimed','uncertain','settled','cancelled')),
  receipt TEXT
) STRICT;
CREATE INDEX by_stream ON effects(stream, state);
