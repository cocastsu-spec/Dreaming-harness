//! Bounded inspection of canonical private SQLite main schema. This is
//! not protection against arbitrary out-of-band writers or restored backups.
//! Shared only by the fixed owned Store domains; no caller SQL or authority.
use super::{required, Error, Result};
use rusqlite::{types::ValueRef, Connection, Transaction};

// Check type and byte bounds before making any owned String. The schema
// checks are not used as proof that an existing database is well formed.
pub(super) fn bounded_text<'a>(value: ValueRef<'a>, max: usize) -> Result<&'a str> {
    match value {
        ValueRef::Text(bytes) if bytes.len() <= max =>
            std::str::from_utf8(bytes).map_err(|_| Error::Invalid),
        _ => Err(Error::Invalid),
    }
}

pub(super) fn workspace_identity(db: &Connection) -> Result<(String, String)> {
    let mut stmt = db.prepare_cached(
        "SELECT singleton,project,owner FROM main.workspace ORDER BY rowid LIMIT 2")?;
    let mut rows = stmt.query([])?;
    let row = rows.next()?.ok_or(Error::Invalid)?;
    if row.get::<_, i64>(0)? != 1 {
        return Err(Error::Invalid);
    }
    let project = bounded_text(row.get_ref(1)?, 4096)?.to_owned();
    let owner = bounded_text(row.get_ref(2)?, 4096)?.to_owned();
    required(&project)?;
    required(&owner)?;
    if rows.next()?.is_some() {
        return Err(Error::Invalid);
    }
    Ok((project, owner))
}

pub(super) fn schema_matches(db: &Connection, name: &str, ddl: &str) -> Result<Option<bool>> {
    let mut stmt = db.prepare_cached("SELECT type,sql FROM main.sqlite_schema WHERE name=?1 LIMIT 2")?;
    let mut rows = stmt.query([name])?;
    let Some(row) = rows.next()? else { return Ok(None); };
    let matched = bounded_text(row.get_ref(0)?,16)? == "table"
        && bounded_text(row.get_ref(1)?,4096)? == ddl;
    if rows.next()?.is_some() { return Err(Error::Invalid); }
    Ok(Some(matched))
}

pub(super) fn install_table(tx: &Transaction<'_>, name: &str, ddl: &str) -> Result<()> {
    match schema_matches(tx,name,ddl)? {
        Some(true) => Ok(()),
        Some(false) => Err(Error::Invalid),
        None => {
            // These are fixed CREATE TABLE statements only, not user SQL.
            // SQLite stores the CREATE statement without a trailing semicolon.
            tx.execute_batch(ddl)?;
            if schema_matches(tx,name,ddl)? != Some(true) { return Err(Error::Invalid); }
            Ok(())
        }
    }
}

// SQLite identifier matching is ASCII case-insensitive. Do not mistake a
// quoted or upper-case spelling of these names for an unrelated table.
fn schema_identifier(value: ValueRef<'_>) -> Result<&str> {
    let name = bounded_text(value,4096)?;
    if name.is_empty() || name.contains('\0') { return Err(Error::Invalid); }
    Ok(name)
}

fn foreign_action(value: ValueRef<'_>) -> Result<&str> {
    let action = bounded_text(value,16)?;
    if !matches!(action,"NO ACTION" | "RESTRICT" | "CASCADE" | "SET NULL" | "SET DEFAULT") {
        return Err(Error::Invalid);
    }
    Ok(action)
}

/// Borrowed, validated SQLite main-schema metadata only. The consumer
/// determines its allowed inbound relationship. Neither this scan nor a
/// numeric ceiling authorizes a caller or executes application SQL.
pub(super) struct ForeignEdge<'a> {
    pub(super) source: &'a str,
    pub(super) id: i64,
    pub(super) seq: i64,
    pub(super) target: &'a str,
    pub(super) from: &'a str,
    pub(super) to: Option<&'a str>,
    pub(super) update: &'a str,
    pub(super) delete: &'a str,
}

const MAX_TABLES: usize = 64;
const MAX_EDGES_PER_TABLE: usize = 256;

pub(super) fn projected_capacity(table_count: usize, missing: usize) -> Result<()> {
    if table_count.checked_add(missing).is_none_or(|n| n>MAX_TABLES) {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) fn reject_main_triggers(db: &Connection) -> Result<()> {
    let trigger: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger')",
        [], |r| r.get(0))?;
    if trigger { return Err(Error::Invalid); }
    Ok(())
}

// The table-valued pragma takes the main table name as a bound value,
// never interpolated SQL. No partial result on malformed/excess metadata.
pub(super) fn inspect_main_foreign_keys(
    db:&Connection, mut accept:impl for<'a> FnMut(ForeignEdge<'a>)->Result<()>,
) -> Result<usize> {
    let mut tables_stmt = db.prepare_cached(
        "SELECT name FROM main.sqlite_schema WHERE type='table' LIMIT 65")?;
    let mut tables = tables_stmt.query([])?;
    let mut edges_stmt = db.prepare_cached(
        "SELECT id,seq,\"table\",\"from\",\"to\",on_update,on_delete,\"match\"
         FROM pragma_foreign_key_list(?1,'main') LIMIT 257")?;
    let mut table_count = 0usize;
    while let Some(table) = tables.next()? {
        if table_count == MAX_TABLES { return Err(Error::Invalid); }
        table_count += 1;
        let name = schema_identifier(table.get_ref(0)?)?;
        let mut edges = edges_stmt.query([name])?;
        let mut edge_count = 0usize;
        while let Some(edge) = edges.next()? {
            if edge_count == MAX_EDGES_PER_TABLE { return Err(Error::Invalid); }
            edge_count += 1;
            let id: i64 = edge.get(0)?;
            let seq: i64 = edge.get(1)?;
            if id < 0 || seq < 0 { return Err(Error::Invalid); }
            let target = schema_identifier(edge.get_ref(2)?)?;
            let from = schema_identifier(edge.get_ref(3)?)?;
            let to = match edge.get_ref(4)? {
                // SQLite reports NULL on the valid implicit parent PK form.
                ValueRef::Null => None,
                other => Some(schema_identifier(other)?),
            };
            let update = foreign_action(edge.get_ref(5)?)?;
            let delete = foreign_action(edge.get_ref(6)?)?;
            if bounded_text(edge.get_ref(7)?,16)? != "NONE" {
                return Err(Error::Invalid);
            }
            accept(ForeignEdge { source:name, id, seq, target, from, to, update, delete })?;
        }
    }
    Ok(table_count)
}
