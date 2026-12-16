//! Explicit owner-only discovery on the already pinned local executable.
//! No thread, turn, user input, project configuration, cache file or token.
use super::*;
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};

const PAGE_SIZE: usize = 32;
const MAX_PAGES: usize = 8;
const EFFORTS: [&str; 6] = ["none", "minimal", "low", "medium", "high", "xhigh"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCatalog {
    source: &'static str,
    status: Status,
    observed_at_ms: u64,
    models: Vec<Model>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Available,
    Empty,
    SignedOut,
    Unavailable,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    id: String,
    display_name: String,
    reasoning: Vec<&'static str>,
    default_reasoning: Option<&'static str>,
}

fn label(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| valid(s) && s.len() <= 256 && s.trim() == *s)
        .ok_or_else(|| INVALID.into())
}
fn row(v: &Value) -> Result<Option<Model>> {
    if v["hidden"].as_bool().ok_or(INVALID)? {
        return Ok(None);
    }
    // T3 CodexProvider uses the provider's launch slug, not the catalog
    // row's opaque identity. No reasoning choices borrowed from other rows.
    let id = label(&v["model"])?;
    if id.starts_with('-')
        || id.eq_ignore_ascii_case("unavailable")
        || id.eq_ignore_ascii_case("default")
    {
        return Err(INVALID.into());
    }
    let display_name = label(&v["displayName"])?;
    let options = v["supportedReasoningEfforts"]
        .as_array()
        .filter(|a| a.len() <= 64)
        .ok_or(INVALID)?;
    let mut offered = HashSet::new();
    for effort in options {
        offered.insert(label(&effort["reasoningEffort"])?);
    }
    let reasoning = EFFORTS
        .into_iter()
        .filter(|val| offered.contains(val))
        .collect::<Vec<_>>();
    // Keep absent/null and unrecognized names compatible with older and
    // future providers. An explicit non-null default is typed metadata, not
    // an absent default: reject malformed rows rather than publishing a
    // partial or misleading catalog.
    let advertised_default = v
        .get("defaultReasoningEffort")
        .filter(|value| !value.is_null())
        .map(label)
        .transpose()?;
    let default_reasoning = reasoning
        .iter()
        .copied()
        .find(|effort| Some(*effort) == advertised_default);
    Ok(Some(Model {
        id: id.into(),
        display_name: display_name.into(),
        reasoning,
        default_reasoning,
    }))
}

async fn read(project: &Path, cwd: &Path, pipe: &mut Pipe) -> Result<(Status, Vec<Model>)> {
    let init = rpc(
        pipe,
        "initialize",
        json!({
            "clientInfo":{"name":"dreaming", "version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }),
    )
    .await?;
    workspace::verify_home(project, &init)?;
    pipe.write(json!({"method":"initialized"})).await?;
    let account = rpc(pipe, "account/read", json!({"refreshToken":false})).await?;
    if account["requiresOpenaiAuth"] == true && account.get("account").is_some_and(Value::is_null) {
        return Ok((Status::SignedOut, Vec::new()));
    }
    if !matches!(
        account["account"]["type"].as_str(),
        Some("chatgpt" | "apiKey")
    ) {
        return Err(INVALID.into());
    }
    workspace::check_config(cwd, pipe, &account).await?;
    let mut models = Vec::new();
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    let mut cursor = Value::Null;
    for index in 0..MAX_PAGES {
        let params = json!({
            "modelProvider": "openai",
            "includeHidden": false,
            "limit": PAGE_SIZE,
            "cursor": cursor,
        });
        let page = correlated_rpc(pipe, &format!("catalog-{index}"), "model/list", params).await?;
        let rows = page["data"]
            .as_array()
            .filter(|r| r.len() <= PAGE_SIZE)
            .ok_or(INVALID)?;
        for v in rows {
            if let Some(model) = row(v)? {
                if !ids.insert(model.id.clone()) {
                    return Err(INVALID.into());
                }
                models.push(model);
            }
        }
        if page["nextCursor"].is_null() {
            let status = if models.is_empty() {
                Status::Empty
            } else {
                Status::Available
            };
            return Ok((status, models));
        }
        let next = identity(&page["nextCursor"])?;
        if !seen.insert(next.clone()) {
            return Err(INVALID.into());
        }
        cursor = Value::String(next);
    }
    Err(INVALID.into())
}

impl NativeRuntime {
    /// Only a clone of the same owner-supplied pin can publish this result.
    pub fn same_codex_binding(&self, other: &Self) -> bool {
        match (&self.pins[0], &other.pins[0]) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    /// Probe once. A catalog is a selection aid, never a runtime grant,
    /// a verified model, a fresh quota reading or permission to send.
    pub async fn local_codex_models(&self, project: &Path, data: &Path) -> LocalCatalog {
        let (status, models) = self
            .probe(project, data)
            .await
            .unwrap_or((Status::Unavailable, Vec::new()));
        LocalCatalog {
            source: "codex-app-server",
            status,
            models,
            observed_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        }
    }

    async fn probe(&self, project: &Path, data: &Path) -> Result<(Status, Vec<Model>)> {
        let bin = self.launch_path(Provider::Codex).await.ok_or(INVALID)?;
        let home = workspace::home(project)?;
        let scratch = scratch::Scratch::new("catalog", project, data, bin, Some(&home))?;
        let cwd = scratch.path();
        let mut command = owned_command(bin, cwd, Provider::Codex);
        for key in ["TMPDIR", "TEMP", "TMP"] {
            command.env(key, cwd);
        }
        configure_base(&mut command);
        workspace::configure(&mut command, project)?;
        command.args([
            "-c",
            r#"sandbox_mode="read-only""#,
            "-c",
            r#"approval_policy="never""#,
            "-c",
            "features.shell_tool=false",
            "-c",
            "features.unified_exec=false",
        ]);
        tree::configure(&mut command);
        let mut child = command.spawn().map_err(|_| INVALID)?;
        let tree = match tree::attach(&child) {
            Ok(tree) => tree,
            Err(_) => {
                reap(&mut child).await?;
                return Err(INVALID.into());
            }
        };
        let mut pipe = Pipe {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().ok_or(INVALID)?),
            partial: vec![],
        };
        let outcome = timeout(Duration::from_secs(8), read(project, cwd, &mut pipe)).await;
        drop(pipe);
        drop(tree);
        reap(&mut child).await?;
        if !self.available(Provider::Codex) {
            return Err(INVALID.into());
        }
        outcome.map_err(|_| INVALID)?
    }
}
