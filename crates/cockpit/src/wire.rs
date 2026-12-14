//! Cockpit Tools 1.6.0, jlcodes99/cockpit-tools@95370197197957e9166086689255cfdb30b052f7.
//! See codex_local_access_{native_catalog,remote_protocol,native_diagnostics}.rs.
//! Parse allowlisted fields only. Raw responses (including key labels) stay out of projections.
use crate::{Error, Model, Quota, Usage, Window, MAX_BODY_BYTES};
use serde::{de::DeserializeOwned, Deserialize};
use std::collections::BTreeSet;

pub(super) fn body((status, bytes): (u16, Vec<u8>)) -> Result<Vec<u8>, Error> {
    match status {
        200 if bytes.len() <= MAX_BODY_BYTES => Ok(bytes),
        401 => Err(Error::Unauthorized),
        403 => Err(Error::Forbidden),
        404 | 405 | 501 => Err(Error::Unsupported),
        429 => Err(Error::RateLimited),
        408 | 500..=599 => Err(Error::Offline),
        _ => Err(Error::Incompatible),
    }
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(bytes).map_err(|_| Error::Incompatible)
}

fn protocol(product: &str, version: u32) -> Result<(), Error> {
    if product == "cockpit-tools" && version == 1 {
        Ok(())
    } else {
        Err(Error::Incompatible)
    }
}

pub(super) struct Connection {
    pub service_id: String,
    pub models: BTreeSet<String>,
    pub usage: bool,
    pub responses: bool,
}

pub(super) fn connection(bytes: Vec<u8>) -> Result<Connection, Error> {
    #[derive(Deserialize)]
    struct Capabilities {
        #[serde(default)]
        usage: bool,
        #[serde(default)]
        responses: bool,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw {
        product: String,
        protocol_version: u32,
        status: String,
        service_id: String,
        models: Vec<String>,
        capabilities: Capabilities,
    }
    let raw: Raw = parse(&bytes)?;
    protocol(&raw.product, raw.protocol_version)?;
    if raw.service_id.trim().is_empty() {
        return Err(Error::Incompatible);
    }
    match raw.status.as_str() {
        "active" => Ok(Connection {
            service_id: raw.service_id,
            models: raw.models.into_iter().collect(),
            usage: raw.capabilities.usage,
            responses: raw.capabilities.responses,
        }),
        "disabled" | "service_disabled" => Err(Error::Disabled),
        "token_limit_reached" | "budget_limit_reached" => Err(Error::QuotaExhausted),
        _ => Err(Error::Incompatible),
    }
}

pub(super) fn models(bytes: Vec<u8>, connection: &Connection) -> Result<Vec<Model>, Error> {
    #[derive(Deserialize, Default)]
    struct Info {
        #[serde(default)]
        supported_reasoning_efforts: Vec<String>,
        context_length: Option<u64>,
    }
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        display_name: Option<String>,
        owned_by: Option<String>,
        #[serde(default)]
        capabilities: Vec<String>,
        #[serde(default)]
        model_info: Info,
        context_length: Option<u64>,
    }
    #[derive(Deserialize)]
    struct Catalog {
        data: Vec<Entry>,
    }
    let raw: Catalog = parse(&bytes)?;
    let mut seen = BTreeSet::new();
    let mut catalog = Vec::new();
    for entry in raw.data {
        if entry.id.trim().is_empty()
            || entry.id.chars().any(char::is_control)
            || !seen.insert(entry.id.clone())
        {
            return Err(Error::Incompatible);
        }
        if connection.models.contains(&entry.id) {
            catalog.push(Model {
                id: entry.id,
                display_name: entry.display_name,
                owned_by: entry.owned_by,
                capabilities: entry.capabilities,
                reasoning_efforts: entry.model_info.supported_reasoning_efforts,
                context_length: entry.context_length.or(entry.model_info.context_length),
            });
        }
    }
    Ok(catalog)
}

pub(super) fn quota(bytes: Vec<u8>) -> Result<(Quota, bool), Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Pool {
        version: u32,
        scope: String,
        stale: bool,
        updated_at: Option<u64>,
        account_count: Option<u64>,
        missing_account_count: Option<u64>,
        available_account_count: Option<u64>,
        weekly_remaining_percent: Option<u64>,
        weekly_capacity_percent: Option<u64>,
        five_hour_remaining_percent: Option<u64>,
        five_hour_capacity_percent: Option<u64>,
    }
    let pool: Pool = parse(&bytes)?;
    if pool.version != 1 || pool.scope != "api_key_account_pool" {
        return Err(Error::Incompatible);
    }
    Ok((
        Quota {
            scope: "api_key_account_pool",
            account_count: pool.account_count,
            missing_account_count: pool.missing_account_count,
            available_account_count: pool.available_account_count,
            updated_at: pool.updated_at.filter(|n| *n > 0),
            weekly: Window::new(pool.weekly_remaining_percent, pool.weekly_capacity_percent),
            five_hour: Window::new(
                pool.five_hour_remaining_percent,
                pool.five_hour_capacity_percent,
            ),
        },
        pool.stale,
    ))
}

pub(super) fn usage(bytes: Vec<u8>) -> Result<Usage, Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Stats {
        request_count: Option<u64>,
        total_tokens: Option<u64>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        estimated_cost_usd: Option<f64>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Envelope {
        product: String,
        protocol_version: u32,
        range: String,
        updated_at: Option<u64>,
        usage: Stats,
    }
    let raw: Envelope = parse(&bytes)?;
    protocol(&raw.product, raw.protocol_version)?;
    if raw.range != "week" || raw.usage.estimated_cost_usd.is_some_and(|n| n < 0.0) {
        return Err(Error::Incompatible);
    }
    Ok(Usage {
        scope: "api_key",
        range: "week",
        updated_at_ms: raw.updated_at.filter(|n| *n > 0),
        request_count: raw.usage.request_count,
        total_tokens: raw.usage.total_tokens,
        input_tokens: raw.usage.input_tokens,
        output_tokens: raw.usage.output_tokens,
        estimated_cost_usd: raw.usage.estimated_cost_usd,
    })
}
