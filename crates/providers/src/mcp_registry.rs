//! Test-only, inert metadata parser for the official MCP Registry v0.1.
//! Reference: modelcontextprotocol/registry@1b35b2fa8b6628459199bb0482daec036ef25da5
//! (pkg/api/v0/types.go, docs/reference/api/openapi.yaml) and
//! modelcontextprotocol/static@0879d12c63893aad3899a36da0c159c09e689c39
//! (schemas/2025-12-11/server.schema.json). Independent Rust implementation.
//! This is neither a full JSON Schema validator nor a capability/launch grant.
//! No HTTP, installation, secret input, configuration, export or production caller.

use serde::{
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use std::{collections::BTreeSet, fmt, marker::PhantomData};

const SCHEMA: &str = "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json";
// Local consumer limits, not upstream publication limits. A legitimate legacy
// response exceeding a local limit is rejected, never truncated into a page.
const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 32;
const MAX_DEPTH: usize = 64; // root container is depth 1; scalars add no depth
const MAX_NODES: usize = 65_536; // JSON values and decoded object keys
const MAX_STRING: usize = 4096; // decoded UTF-8 bytes, including ignored strings/keys
const MAX_CURSOR: usize = 2048; // decoded bytes; never interpreted or normalized
const MAX_SEEN_CURSORS: usize = 32;
const MAX_NAME: usize = 200;
const MAX_VERSION: usize = 255; // Unicode scalars
const MAX_DESCRIPTION: usize = 100; // Unicode scalars
const MAX_TITLE: usize = 100; // Unicode scalars

// Fixed diagnostics only. Never return a serde diagnostic, input, cursor,
// publisher field, URL or credential in an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reject {
    Limit,
    DuplicateKey,
    Malformed,
    UnsupportedSchema,
    InvalidIdentity,
    InvalidText,
    CountMismatch,
    DuplicateIdentity,
    RepeatedCursor,
    NotFound,
    IdentityMismatch,
}

// Preflight every object, including ignored extension/transport metadata.
// Typed serde alone could silently ignore duplicates in unprojected fields;
// serde_json::Value would collapse duplicates before validation.
#[derive(Default)]
struct Budget {
    nodes: usize,
    rejection: Option<Reject>,
}

impl Budget {
    fn reject<T, E: de::Error>(&mut self, reason: Reject) -> Result<T, E> {
        self.rejection = Some(reason);
        Err(E::custom("registry input rejected"))
    }

    fn node<E: de::Error>(&mut self) -> Result<(), E> {
        if self.nodes >= MAX_NODES {
            return self.reject(Reject::Limit);
        }
        self.nodes += 1;
        Ok(())
    }

    fn string<E: de::Error>(&mut self, value: &str) -> Result<(), E> {
        if value.len() > MAX_STRING {
            return self.reject(Reject::Limit);
        }
        Ok(())
    }

    fn depth<E: de::Error>(&mut self, depth: usize) -> Result<(), E> {
        if depth > MAX_DEPTH {
            return self.reject(Reject::Limit);
        }
        Ok(())
    }
}

struct Scan<'a> {
    budget: &'a mut Budget,
    depth: usize,
    root_rows: bool,
}

impl<'de> DeserializeSeed<'de> for Scan<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<(), D::Error> {
        self.budget.node::<D::Error>()?;
        input.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Scan<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON")
    }

    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<(), E> {
        self.budget.string(value)
    }
    fn visit_string<E: de::Error>(self, value: String) -> Result<(), E> {
        self.budget.string(&value)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let depth = self.depth + 1;
        self.budget.depth::<A::Error>(depth)?;
        let mut count = 0;
        while seq
            .next_element_seed(Scan {
                budget: &mut *self.budget,
                depth,
                root_rows: false,
            })?
            .is_some()
        {
            count += 1;
            if self.root_rows && count > MAX_ROWS {
                return self.budget.reject(Reject::Limit);
            }
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let depth = self.depth + 1;
        self.budget.depth::<A::Error>(depth)?;
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            // String keys have already been decoded by serde (including
            // escapes), so literal and escape-equivalent keys collide.
            self.budget.node::<A::Error>()?;
            self.budget.string::<A::Error>(&key)?;
            let root_rows = depth == 1 && key == "servers";
            if !keys.insert(key) {
                return self.budget.reject(Reject::DuplicateKey);
            }
            map.next_value_seed(Scan {
                budget: &mut *self.budget,
                depth,
                root_rows,
            })?;
        }
        Ok(())
    }
}

fn check_json(bytes: &[u8]) -> Result<(), Reject> {
    // Bound raw allocation/scan first; per-key/string limits apply after
    // JSON decoding. A single temporary decoded string cannot exceed
    // the already bounded input. No Value tree is retained by preflight.
    if bytes.len() > MAX_BODY {
        return Err(Reject::Limit);
    }
    let mut budget = Budget::default();
    let mut input = serde_json::Deserializer::from_slice(bytes);
    let result = Scan {
        budget: &mut budget,
        depth: 0,
        root_rows: false,
    }
    .deserialize(&mut input)
    .and_then(|()| input.end());
    result.map_err(|_| budget.rejection.unwrap_or(Reject::Malformed))
}

// Disallow a known field from the opposite envelope even if null. Other
// additive unknown fields remain inert, subject to the same preflight.
fn reject_present<'de, D: Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(de::Error::custom("mixed registry envelope"))
}

// Serde's derived named structs can also accept positional sequences.
// Force a JSON object at every known object boundary, then pass only a map
// to the existing derived parser. Option<Object<T>> still accepts null
// or absence as intended. Unknown values remain inert after preflight.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct MapOnly<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapOnly<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("registry JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        input.deserialize_map(MapOnly::<T>(PhantomData))
    }
}

#[derive(Deserialize)]
struct WirePage {
    servers: WireRows,
    metadata: Object<WirePageMeta>,
    #[serde(default, rename = "server", deserialize_with = "reject_present")]
    _detail: (),
    #[serde(default, rename = "_meta", deserialize_with = "reject_present")]
    _detail_meta: (),
}

struct WireRows(Vec<WireRecord>);

impl<'de> Deserialize<'de> for WireRows {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Rows;
        impl<'de> Visitor<'de> for Rows {
            type Value = WireRows;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bounded server list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<WireRows, A::Error> {
                let mut rows = Vec::new();
                while rows.len() < MAX_ROWS {
                    match seq.next_element::<Object<WireRecord>>()? {
                        Some(Object(row)) => rows.push(row),
                        None => return Ok(WireRows(rows)),
                    }
                }
                // Do not allocate or project a 33rd row. Entire page rejects.
                if seq.next_element::<IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("registry row limit"));
                }
                Ok(WireRows(rows))
            }
        }
        input.deserialize_seq(Rows)
    }
}

#[derive(Deserialize)]
struct WirePageMeta {
    count: u64,
    #[serde(rename = "nextCursor")]
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct WireRecord {
    server: Object<WireServer>,
    #[serde(rename = "_meta")]
    meta: Option<Object<WireResponseMeta>>,
    #[serde(default, rename = "servers", deserialize_with = "reject_present")]
    _list: (),
    #[serde(default, rename = "metadata", deserialize_with = "reject_present")]
    _list_meta: (),
}

// Explicit metadata allowlist. Unknown extensions, repository/website/icon
// URLs, packages, remotes, args, headers, env, inputs, defaults and publisher
// metadata are not projected or used to build commands/configuration.
#[derive(Deserialize)]
struct WireServer {
    #[serde(rename = "$schema")]
    schema: String,
    name: String,
    version: String,
    description: String,
    title: Option<String>,
}

#[derive(Deserialize)]
struct WireResponseMeta {
    #[serde(rename = "io.modelcontextprotocol.registry/official")]
    official: Option<Object<WireOfficial>>,
}

#[derive(Deserialize)]
struct WireOfficial {
    status: Option<String>,
    #[serde(rename = "isLatest")]
    is_latest: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lifecycle {
    Active,
    Deprecated,
    Deleted,
    Unknown,
}

// Private, inert metadata only; never serialize as provider configuration.
// Strings are plain text data, not HTML, URL destinations or filesystem
// paths. A future renderer must escape text. There is no renderer here.
#[derive(PartialEq, Eq)]
struct Record {
    name: String,
    version: String,
    description: String,
    title: Option<String>,
    lifecycle: Lifecycle,
    is_latest: Option<bool>,
}

struct Page {
    rows: Vec<Record>,
    next_cursor: Option<String>,
}

fn valid_name(name: &str) -> bool {
    if !(3..=MAX_NAME).contains(&name.len()) {
        return false;
    }
    let Some((namespace, slug)) = name.split_once('/') else {
        return false;
    };
    !namespace.is_empty()
        && !slug.is_empty()
        && namespace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn valid_text(text: &str, max: usize) -> bool {
    // Check a byte bound first, including for the caller's requested key;
    // do not scan arbitrarily large caller-provided strings to count scalars.
    text.len() <= max * 4
        && !text.trim().is_empty()
        && text.chars().count() <= max
        && !text.chars().any(char::is_control)
}

fn valid_version(version: &str) -> bool {
    // Version is an exact opaque identifier; no semver sorting/range
    // interpretation and no alias substitution. "latest" is an API alias,
    // never an explicit selected version. Preserve every admitted byte.
    valid_text(version, MAX_VERSION)
        && version.trim() == version
        && !version.eq_ignore_ascii_case("latest")
}

fn validate_key(name: &str, version: &str) -> Result<(), Reject> {
    if !valid_name(name) || !valid_version(version) {
        return Err(Reject::InvalidIdentity);
    }
    Ok(())
}

fn project(row: WireRecord) -> Result<Record, Reject> {
    let Object(server) = row.server;
    if server.schema != SCHEMA {
        // Do not fetch the URI or assume an unknown schema is compatible.
        return Err(Reject::UnsupportedSchema);
    }
    validate_key(&server.name, &server.version)?;
    if !valid_text(&server.description, MAX_DESCRIPTION)
        || server
            .title
            .as_deref()
            .is_some_and(|title| !valid_text(title, MAX_TITLE))
    {
        return Err(Reject::InvalidText);
    }
    let official = row
        .meta
        .and_then(|Object(meta)| meta.official)
        .map(|Object(official)| official);
    let lifecycle = match official.as_ref().and_then(|m| m.status.as_deref()) {
        Some("active") => Lifecycle::Active,
        Some("deprecated") => Lifecycle::Deprecated,
        Some("deleted") => Lifecycle::Deleted,
        _ => Lifecycle::Unknown,
    };
    // isLatest and lifecycle are independent annotations, never evidence
    // of capability or a reason to pick another version automatically.
    let is_latest = official.and_then(|m| m.is_latest);
    Ok(Record {
        name: server.name,
        version: server.version,
        description: server.description,
        title: server.title,
        lifecycle,
        is_latest,
    })
}

fn parse_page(bytes: &[u8]) -> Result<Page, Reject> {
    // Both passes use the exact same immutable byte slice.
    check_json(bytes)?;
    let Object(wire): Object<WirePage> =
        serde_json::from_slice(bytes).map_err(|_| Reject::Malformed)?;
    let Object(metadata) = wire.metadata;
    if metadata.count != wire.servers.0.len() as u64 {
        return Err(Reject::CountMismatch);
    }
    let mut identities = BTreeSet::new();
    let mut rows = Vec::with_capacity(wire.servers.0.len());
    for row in wire.servers.0 {
        let record = project(row)?;
        if !identities.insert((record.name.clone(), record.version.clone())) {
            return Err(Reject::DuplicateIdentity);
        }
        rows.push(record);
    }
    let next_cursor = metadata.next_cursor.filter(|c| !c.is_empty());
    if next_cursor.as_ref().is_some_and(|c| c.len() > MAX_CURSOR) {
        return Err(Reject::Limit);
    }
    Ok(Page { rows, next_cursor })
}

// Pure witness for a hypothetical caller's bounded cursor history. Does not
// request or follow anything. Omitted/null/empty is terminal, all other
// bytes remain opaque, including leading/trailing spaces and percent tokens.
fn unseen_cursor<'a>(page: &'a Page, seen: &[&str]) -> Result<Option<&'a str>, Reject> {
    if seen.len() > MAX_SEEN_CURSORS || seen.iter().any(|c| c.len() > MAX_CURSOR) {
        return Err(Reject::Limit);
    }
    let cursor = page.next_cursor.as_deref();
    if cursor.is_some_and(|value| seen.contains(&value)) {
        return Err(Reject::RepeatedCursor);
    }
    Ok(cursor)
}

// Explicit inspection, not launch selection. Deprecated/deleted/unknown may
// be inspected with their exact annotation; no first/latest fallback.
fn inspect_exact<'a>(page: &'a Page, name: &str, version: &str) -> Result<&'a Record, Reject> {
    validate_key(name, version)?;
    page.rows
        .iter()
        .find(|r| r.name == name && r.version == version)
        .ok_or(Reject::NotFound)
}

fn parse_detail(bytes: &[u8], name: &str, version: &str) -> Result<Record, Reject> {
    validate_key(name, version)?;
    check_json(bytes)?;
    let Object(wire): Object<WireRecord> =
        serde_json::from_slice(bytes).map_err(|_| Reject::Malformed)?;
    let record = project(wire)?;
    if record.name != name || record.version != version {
        return Err(Reject::IdentityMismatch);
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const NAME: &str = "io.example/Server";
    const VERSION: &str = "1.2.0";
    const OFFICIAL: &str = "io.modelcontextprotocol.registry/official";

    fn row(name: &str, version: &str, status: &str, latest: bool) -> Value {
        json!({
            "server": {
                "$schema": SCHEMA,
                "name": name,
                "version": version,
                "description": "Example metadata",
                "title": "Example"
            },
            "_meta": {
                (OFFICIAL): {"status": status, "isLatest": latest}
            }
        })
    }

    fn fixture_row() -> Value {
        row(NAME, VERSION, "active", false)
    }

    fn page(rows: Vec<Value>, cursor: Option<Value>) -> Value {
        let count = rows.len();
        let mut value = json!({"servers": rows, "metadata": {"count": count}});
        if let Some(cursor) = cursor {
            value["metadata"]["nextCursor"] = cursor;
        }
        value
    }

    fn bytes(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    fn detail(value: &Value) -> Result<Record, Reject> {
        parse_detail(&bytes(value), NAME, VERSION)
    }

    #[test]
    fn mcp_registry_exact_versions_and_independent_lifecycle() {
        let value = page(
            vec![
                row(NAME, "1.10.0", "deprecated", true),
                row(NAME, VERSION, "active", false),
                row(NAME, "release+build", "deleted", false),
                row(NAME, "preview-alpha", "future-status", true),
                row("io.example/Other", VERSION, "active", true),
            ],
            None,
        );
        let parsed = parse_page(&bytes(&value)).unwrap();
        assert_eq!(
            parsed.rows.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(),
            ["1.10.0", VERSION, "release+build", "preview-alpha", VERSION]
        );
        let old = inspect_exact(&parsed, NAME, "1.10.0").unwrap();
        assert_eq!(old.lifecycle, Lifecycle::Deprecated);
        assert_eq!(old.is_latest, Some(true));
        let active = inspect_exact(&parsed, NAME, VERSION).unwrap();
        assert_eq!(active.lifecycle, Lifecycle::Active);
        assert_eq!(active.is_latest, Some(false));
        let deleted = inspect_exact(&parsed, NAME, "release+build").unwrap();
        assert_eq!(deleted.lifecycle, Lifecycle::Deleted);
        let unknown = inspect_exact(&parsed, NAME, "preview-alpha").unwrap();
        assert_eq!(unknown.lifecycle, Lifecycle::Unknown);
        assert_eq!(unknown.is_latest, Some(true));
        assert!(matches!(
            inspect_exact(&parsed, NAME, "latest"),
            Err(Reject::InvalidIdentity)
        ));
        assert!(matches!(
            inspect_exact(&parsed, NAME, "1.x"),
            Err(Reject::NotFound)
        ));
        assert!(matches!(
            inspect_exact(&parsed, "io.example/server", VERSION),
            Err(Reject::NotFound)
        ));
        assert!(matches!(
            inspect_exact(&parsed, NAME, "1.2.1"),
            Err(Reject::NotFound)
        ));
        for (version, status, latest, lifecycle) in [
            (VERSION, "active", false, Lifecycle::Active),
            ("release+build", "deleted", false, Lifecycle::Deleted),
            ("1.10.0", "deprecated", true, Lifecycle::Deprecated),
        ] {
            let exact =
                parse_detail(&bytes(&row(NAME, version, status, latest)), NAME, version).unwrap();
            assert_eq!(exact.version, version);
            assert_eq!(exact.lifecycle, lifecycle);
            assert_eq!(exact.is_latest, Some(latest));
        }
        assert!(matches!(
            parse_detail(&bytes(&row(NAME, "1.10.0", "active", true)), NAME, VERSION),
            Err(Reject::IdentityMismatch)
        ));
        assert!(matches!(
            parse_detail(
                &bytes(&row("io.example/server", VERSION, "active", true)),
                NAME,
                VERSION
            ),
            Err(Reject::IdentityMismatch)
        ));
        assert!(matches!(
            parse_detail(&bytes(&fixture_row()), NAME, "latest"),
            Err(Reject::InvalidIdentity)
        ));
        let duplicate = page(vec![fixture_row(), fixture_row()], None);
        assert!(matches!(
            parse_page(&bytes(&duplicate)),
            Err(Reject::DuplicateIdentity)
        ));
    }

    #[test]
    fn mcp_registry_page_metadata_is_bounded_and_cursor_is_opaque() {
        for cursor in [None, Some(Value::Null), Some(json!(""))] {
            let parsed = parse_page(&bytes(&page(vec![], cursor))).unwrap();
            assert!(parsed.rows.is_empty());
            assert_eq!(unseen_cursor(&parsed, &[]), Ok(None));
        }
        let opaque = " %3A+cursor/β ";
        let parsed =
            parse_page(&bytes(&page(vec![fixture_row()], Some(json!(opaque))))).unwrap();
        assert_eq!(unseen_cursor(&parsed, &["previous"]), Ok(Some(opaque)));
        assert_eq!(
            unseen_cursor(&parsed, &["old", opaque]),
            Err(Reject::RepeatedCursor)
        );
        for n in [MAX_CURSOR - 1, MAX_CURSOR, MAX_CURSOR + 1] {
            let cursor = "c".repeat(n);
            let parsed = parse_page(&bytes(&page(vec![], Some(json!(cursor)))));
            if n <= MAX_CURSOR {
                let parsed = parsed.unwrap();
                assert_eq!(unseen_cursor(&parsed, &[]), Ok(Some(cursor.as_str())));
            } else {
                assert!(matches!(parsed, Err(Reject::Limit)));
            }
        }
        for n in [
            MAX_SEEN_CURSORS - 1,
            MAX_SEEN_CURSORS,
            MAX_SEEN_CURSORS + 1,
        ] {
            let seen = vec!["prior"; n];
            assert_eq!(
                unseen_cursor(&parsed, &seen),
                if n <= MAX_SEEN_CURSORS {
                    Ok(Some(opaque))
                } else {
                    Err(Reject::Limit)
                }
            );
        }
        for count in [json!(-1), json!(1.5), json!("1"), Value::Null] {
            let mut invalid = page(vec![fixture_row()], None);
            invalid["metadata"]["count"] = count;
            assert!(matches!(parse_page(&bytes(&invalid)), Err(Reject::Malformed)));
        }
        let mut mismatch = page(vec![fixture_row()], None);
        mismatch["metadata"]["count"] = json!(0);
        assert!(matches!(
            parse_page(&bytes(&mismatch)),
            Err(Reject::CountMismatch)
        ));
        assert!(matches!(
            parse_page(&bytes(&json!({"servers": []}))),
            Err(Reject::Malformed)
        ));
        assert!(matches!(
            parse_page(&bytes(&page(vec![], Some(json!(true))))),
            Err(Reject::Malformed)
        ));
        assert!(matches!(
            parse_page(&bytes(&fixture_row())),
            Err(Reject::Malformed)
        ));
        assert!(matches!(
            parse_detail(&bytes(&page(vec![fixture_row()], None)), NAME, VERSION),
            Err(Reject::Malformed)
        ));
        let mut mixed_page = page(vec![fixture_row()], None);
        mixed_page["server"] = Value::Null;
        assert!(matches!(
            parse_page(&bytes(&mixed_page)),
            Err(Reject::Malformed)
        ));
        let mut mixed_detail = fixture_row();
        mixed_detail["metadata"] = Value::Null;
        assert!(matches!(detail(&mixed_detail), Err(Reject::Malformed)));
        let oversized_seen = "x".repeat(MAX_CURSOR + 1);
        assert_eq!(
            unseen_cursor(&parsed, &[oversized_seen.as_str()]),
            Err(Reject::Limit)
        );
    }

    #[test]
    fn mcp_registry_rejects_duplicate_decoded_keys_and_bad_shape() {
        for input in [
            br#"{"server":null,"server":null}"#.as_slice(),
            br#"{"unknown":{"key":0,"\u006bey":1}}"#,
            br#"{"unknown":[{"nested":0,"nested":1}]}"#,
            br#"{"metadata":{"count":0,"\u0063ount":0}}"#,
            br#"{"servers":[],"\u0073ervers":[]}"#,
        ] {
            assert_eq!(check_json(input), Err(Reject::DuplicateKey));
            assert!(matches!(
                parse_page(input),
                Err(Reject::DuplicateKey)
            ));
        }
        for input in [
            br#"{"servers":[}"#.as_slice(),
            br#"{} {}"#,
            br#"{"bad":"\uD800"}"#,
            b"\xff",
        ] {
            assert!(matches!(parse_page(input), Err(Reject::Malformed)));
        }
        let mut bad = fixture_row();
        bad["server"]["$schema"] = json!("https://example.invalid/unknown-schema");
        assert!(matches!(detail(&bad), Err(Reject::UnsupportedSchema)));
        assert!(matches!(
            parse_page(&bytes(&page(vec![fixture_row(), bad.clone()], None))),
            Err(Reject::UnsupportedSchema)
        ));
        bad["server"].as_object_mut().unwrap().remove("$schema");
        assert!(matches!(detail(&bad), Err(Reject::Malformed)));
        let mut wrong = fixture_row();
        wrong["server"]["name"] = json!(123);
        assert!(matches!(detail(&wrong), Err(Reject::Malformed)));
        let mut wrong = fixture_row();
        wrong["_meta"][OFFICIAL]["status"] = json!(123);
        assert!(matches!(detail(&wrong), Err(Reject::Malformed)));
        let mut wrong = fixture_row();
        wrong["_meta"][OFFICIAL]["isLatest"] = json!("true");
        assert!(matches!(detail(&wrong), Err(Reject::Malformed)));
        // Positional arrays can supply every field of a derived named
        // struct. Each known object path, including the wrappers and list
        // records, must nevertheless reject them as malformed JSON shape.
        let valid = fixture_row();
        let positional_page = json!([[valid.clone()], {"count": 1}]);
        assert!(matches!(
            parse_page(&bytes(&positional_page)),
            Err(Reject::Malformed)
        ));
        let positional_record = json!([valid["server"].clone(), valid["_meta"].clone()]);
        assert!(matches!(
            detail(&positional_record),
            Err(Reject::Malformed)
        ));
        assert!(matches!(
            parse_page(&bytes(&page(vec![positional_record], None))),
            Err(Reject::Malformed)
        ));
        let mut positional_page_meta = page(vec![valid.clone()], None);
        positional_page_meta["metadata"] = json!([1, null]);
        assert!(matches!(
            parse_page(&bytes(&positional_page_meta)),
            Err(Reject::Malformed)
        ));
        let mut positional_server = valid.clone();
        positional_server["server"] =
            json!([SCHEMA, NAME, VERSION, "Example metadata", "Example"]);
        let mut positional_response_meta = valid.clone();
        positional_response_meta["_meta"] = json!([{"status":"active","isLatest":false}]);
        let mut positional_official_meta = valid.clone();
        positional_official_meta["_meta"][OFFICIAL] = json!(["active", false]);
        for wrong in [
            positional_server,
            positional_response_meta,
            positional_official_meta,
        ] {
            assert!(matches!(detail(&wrong), Err(Reject::Malformed)));
            assert!(matches!(
                parse_page(&bytes(&page(vec![wrong], None))),
                Err(Reject::Malformed)
            ));
        }
        let mut unknown_array = valid.clone();
        unknown_array["extension"] = json!([1, {"nested": [null, "literal"]}]);
        unknown_array["server"]["extension"] = json!([true, {"nested": []}]);
        unknown_array["_meta"]["extension"] = json!([{}, false]);
        unknown_array["_meta"][OFFICIAL]["extension"] = json!([null, 1]);
        assert!(detail(&unknown_array).unwrap() == detail(&valid).unwrap());
        assert!(parse_page(&bytes(&page(vec![unknown_array], None))).is_ok());

        // Null remains distinct from a positional array at optional known
        // objects; it conservatively projects no official annotation.
        let mut null_response_meta = valid.clone();
        null_response_meta["_meta"] = Value::Null;
        let mut null_official_meta = valid;
        null_official_meta["_meta"][OFFICIAL] = Value::Null;
        for no_meta in [null_response_meta, null_official_meta] {
            let unknown = detail(&no_meta).unwrap();
            assert_eq!(unknown.lifecycle, Lifecycle::Unknown);
            assert_eq!(unknown.is_latest, None);
            assert!(parse_page(&bytes(&page(vec![no_meta], None))).is_ok());
        }
        let mut no_status = fixture_row();
        no_status["_meta"].as_object_mut().unwrap().remove(OFFICIAL);
        let unknown = detail(&no_status).unwrap();
        assert_eq!(unknown.lifecycle, Lifecycle::Unknown);
        assert_eq!(unknown.is_latest, None);
    }

    #[test]
    fn mcp_registry_raw_body_and_row_limit_boundaries() {
        let initial = bytes(&fixture_row());
        for n in [MAX_BODY - 1, MAX_BODY, MAX_BODY + 1] {
            let mut input = initial.clone();
            input.resize(n, b' ');
            let parsed = parse_detail(&input, NAME, VERSION);
            if n <= MAX_BODY {
                assert!(parsed.is_ok());
            } else {
                assert!(matches!(parsed, Err(Reject::Limit)));
            }
        }
        for n in [MAX_ROWS - 1, MAX_ROWS, MAX_ROWS + 1] {
            let rows = (0..n)
                .map(|i| row(&format!("io.example/server-{i}"), VERSION, "active", false))
                .collect();
            let parsed = parse_page(&bytes(&page(rows, None)));
            if n <= MAX_ROWS {
                assert_eq!(parsed.unwrap().rows.len(), n);
            } else {
                assert!(matches!(parsed, Err(Reject::Limit)));
            }
        }
    }

    #[test]
    fn mcp_registry_decoded_string_key_depth_and_node_boundaries() {
        for n in [MAX_STRING - 1, MAX_STRING, MAX_STRING + 1] {
            let mut value = fixture_row();
            value["unknown"] = json!("a".repeat(n));
            assert_eq!(detail(&value).is_ok(), n <= MAX_STRING);
            let mut value = fixture_row();
            value.as_object_mut().unwrap().insert("k".repeat(n), json!(0));
            assert_eq!(detail(&value).is_ok(), n <= MAX_STRING);
            // Raw JSON escape length is larger; the actual decoded string
            // has n bytes and is checked independently of the raw cap.
            let escaped = format!(r#""{}""#, "\\u0061".repeat(n));
            assert_eq!(check_json(escaped.as_bytes()).is_ok(), n <= MAX_STRING);
            // Count UTF-8 bytes, not Unicode scalars, for the global limit.
            let multibyte = format!("{}{}", "β".repeat(n / 2), "a".repeat(n % 2));
            assert_eq!(multibyte.len(), n);
            assert_eq!(check_json(&bytes(&json!(multibyte))).is_ok(), n <= MAX_STRING);
        }
        for depth in [MAX_DEPTH - 1, MAX_DEPTH, MAX_DEPTH + 1] {
            // Root object (1) + nested ignored arrays (depth-1).
            let mut input = bytes(&fixture_row());
            assert_eq!(input.pop(), Some(b'}'));
            input.extend_from_slice(b",\"ignored\":");
            input.extend(std::iter::repeat(b'[').take(depth - 1));
            input.push(b'0');
            input.extend(std::iter::repeat(b']').take(depth - 1));
            input.push(b'}');
            assert_eq!(
                parse_detail(&input, NAME, VERSION).is_ok(),
                depth <= MAX_DEPTH
            );
        }
        for n in [MAX_NODES - 1, MAX_NODES, MAX_NODES + 1] {
            // Array root counts as one node; n-1 scalar elements.
            let mut input = Vec::new();
            input.push(b'[');
            for i in 0..n - 1 {
                if i != 0 {
                    input.push(b',');
                }
                input.push(b'0');
            }
            input.push(b']');
            assert_eq!(check_json(&input).is_ok(), n <= MAX_NODES);
        }
    }

    #[test]
    fn mcp_registry_identity_and_plain_text_bounds() {
        for n in [MAX_NAME - 1, MAX_NAME, MAX_NAME + 1] {
            let name = format!("a/{}", "x".repeat(n - 2));
            let value = row(&name, VERSION, "active", false);
            assert_eq!(
                parse_page(&bytes(&page(vec![value], None))).is_ok(),
                n <= MAX_NAME
            );
        }
        for name in ["a/", "/b", "a/b/c", "a b/c", "a/β", "a_/b"] {
            assert!(matches!(
                parse_page(&bytes(&page(vec![row(name, VERSION, "active", false)], None))),
                Err(Reject::InvalidIdentity)
            ));
        }
        assert!(parse_page(&bytes(&page(
            vec![row("a/b", VERSION, "active", false)],
            None
        )))
        .is_ok());
        for n in [MAX_VERSION - 1, MAX_VERSION, MAX_VERSION + 1] {
            let version = "β".repeat(n);
            let value = row(NAME, &version, "active", false);
            assert_eq!(
                parse_page(&bytes(&page(vec![value], None))).is_ok(),
                n <= MAX_VERSION
            );
        }
        for version in ["", " ", " latest", "latest", "LATEST", "v\0x", "v1\n"] {
            assert!(matches!(
                parse_page(&bytes(&page(vec![row(NAME, version, "active", false)], None))),
                Err(Reject::InvalidIdentity)
            ));
        }
        for (field, max) in [("title", MAX_TITLE), ("description", MAX_DESCRIPTION)] {
            for n in [max - 1, max, max + 1] {
                let mut value = fixture_row();
                value["server"][field] = json!("β".repeat(n));
                assert_eq!(detail(&value).is_ok(), n <= max);
            }
            for text in ["", " ", "value\0hidden"] {
                let mut value = fixture_row();
                value["server"][field] = json!(text);
                assert!(matches!(detail(&value), Err(Reject::InvalidText)));
            }
        }
        let mut value = fixture_row();
        value["server"].as_object_mut().unwrap().remove("title");
        assert!(detail(&value).unwrap().title.is_none());
    }

    #[test]
    fn mcp_registry_hostile_metadata_remains_outside_inert_projection() {
        let mut value = row(NAME, VERSION, "deprecated", true);
        value["server"]["title"] = json!("<example> & literal");
        value["server"]["description"] = json!("Plain metadata <not markup>");
        value["server"]["websiteUrl"] = json!("https://example.invalid/unvisited");
        value["server"]["icons"] = json!([{"src":"data:opaque-fixture"}]);
        value["server"]["repository"] = json!({"url":"https://example.invalid/source"});
        value["server"]["packages"] = json!([{
            "runtimeHint":"fixture-ignored",
            "runtimeArguments":[{"value":"fixture-ignored"}],
            "environmentVariables":[{"name":"TEST_ONLY","value":"fixture-secret"}]
        }]);
        value["server"]["remotes"] = json!([{
            "url":"https://example.invalid/remote",
            "headers":[{"name":"TEST_ONLY","value":"fixture-secret"}],
            "variables":{"ignored":{"default":"fixture-secret"}}
        }]);
        value["server"]["_meta"] = json!({
            (OFFICIAL): {"status":"active","isLatest":false},
            "io.modelcontextprotocol.registry/publisher-provided":{"opaque":"fixture-secret"}
        });
        value["_meta"][OFFICIAL]["statusMessage"] = json!("fixture-ignored");
        let projected = detail(&value).unwrap();
        // Compare the complete allowlisted record. No executable config,
        // address, raw metadata, credential, default or publisher override
        // can enter this type. The title remains literal plain text data.
        assert!(
            projected
                == Record {
                    name: NAME.into(),
                    version: VERSION.into(),
                    title: Some("<example> & literal".into()),
                    description: "Plain metadata <not markup>".into(),
                    lifecycle: Lifecycle::Deprecated,
                    is_latest: Some(true),
                }
        );
    }
}
