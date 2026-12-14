//! A server-authorized direct coding turn. Keep the workspace policy at both
//! protocol boundaries: app-server prepares a thread before turn overrides are
//! applied. A stricter turn must not quietly repair a broader negotiation.
use super::*;

// Check the configured path before starting app-server, then attest the
// actual path again at initialize. A project must not contain its own login
// or be nested in a writable provider state directory.
pub(super) fn home(project: &Path) -> Result<PathBuf> {
    let value = match std::env::var_os("CODEX_HOME") {
        Some(path) => PathBuf::from(path),
        None => std::env::home_dir()
            .ok_or("Codex home unavailable.")?
            .join(".codex"),
    };
    if !value.is_absolute() || !value.is_dir() {
        return Err("Codex needs an existing local login directory.".into());
    }
    let home = value
        .canonicalize()
        .map_err(|_| "Codex home unavailable.")?;
    if home.starts_with(project) || project.starts_with(&home) {
        return Err("The Codex login directory and project must be separate.".into());
    }
    Ok(home)
}

pub(super) fn verify_home(project: &Path, init: &Value) -> Result<()> {
    let expected = home(project)?;
    if !init["codexHome"].as_str().is_some_and(|s| {
        Path::new(s).is_absolute() && Path::new(s).canonicalize().ok().as_ref() == Some(&expected)
    }) {
        return Err("Codex reported an unexpected login directory.".into());
    }
    Ok(())
}

pub(super) fn configure(cmd: &mut Command, project: &Path) -> Result<()> {
    cmd.env("CODEX_HOME", home(project)?);
    cmd.args([
        "-c",
        r#"model_provider="openai""#,
        "-c",
        "plugins.unified-computer-use@openai-bundled.enabled=false",
        "-c",
        "allow_login_shell=false",
        "-c",
        r#"shell_environment_policy.inherit="core""#,
        "-c",
        "shell_environment_policy.ignore_default_excludes=false",
        "-c",
        "shell_environment_policy.experimental_use_profile=false",
        "-c",
        "sandbox_workspace_write.exclude_slash_tmp=true",
        "-c",
        "sandbox_workspace_write.exclude_tmpdir_env_var=true",
        "-c",
        "sandbox_workspace_write.network_access=false",
        "-c",
        "sandbox_workspace_write.writable_roots=[]",
    ]);
    Ok(())
}

pub(super) async fn check_config(project: &Path, pipe: &mut Pipe, account: &Value) -> Result<()> {
    if account["requiresOpenaiAuth"] != true || !account["account"].is_object() {
        return Err("Workspace edits require a signed-in local Codex account.".into());
    }
    // Resolve the actual project layers, not just the default CLI config.
    let response = rpc(
        pipe,
        "config/read",
        json!({"includeLayers":false,"cwd":project}),
    )
    .await?;
    let c = &response["config"];
    let limits = &c["sandbox_workspace_write"];
    let shell = &c["shell_environment_policy"];
    if c["model_provider"] != "openai"
        || !c["model_providers"]["openai"].is_null()
        || !c["openai_base_url"].is_null()
        || !c["chatgpt_base_url"].is_null()
            && c["chatgpt_base_url"] != "https://chatgpt.com/backend-api/"
        || !c["experimental_thread_store_endpoint"].is_null()
        || !c["notify"].is_null()
        || c["allow_login_shell"] != false
        || shell["inherit"] != "core"
        || shell["ignore_default_excludes"] != false
        || shell["experimental_use_profile"] != false
        || (!shell["set"].is_null() && !shell["set"].as_object().is_some_and(|m| m.is_empty()))
        || c["web_search"] != "disabled"
        || c["features"]["apps"] != false
        || c["features"]["hooks"] != false
        || c["features"]["multi_agent"] != false
        || !c["plugins"].is_null()
            && !c["plugins"]
                .as_object()
                .is_some_and(|plugins| plugins.values().all(|p| p["enabled"] == false))
        || !c["mcp_servers"].as_object().is_some_and(|v| v.is_empty())
        || limits["network_access"] != false
        || limits["exclude_slash_tmp"] != true
        || limits["exclude_tmpdir_env_var"] != true
        || !limits["writable_roots"]
            .as_array()
            .is_some_and(Vec::is_empty)
    {
        return Err("Codex configuration does not match local workspace policy. Use a dedicated login with no shell overrides, plugins, hooks, MCP servers or custom endpoints.".into());
    }
    Ok(())
}

pub(super) fn check_thread(t: &NativeTurn, result: &Value) -> Result<()> {
    // The sandbox's implicit cwd and any materialised roots must name the
    // project itself. Reject descendants, absent fields and unexpected grants.
    let matches_project = |v: &Value| {
        v.as_str().is_some_and(|s| {
            Path::new(s).is_absolute() && Path::new(s).canonicalize().as_ref().ok() == Some(&t.cwd)
        })
    };
    let sandbox = &result["sandbox"];
    if result["modelProvider"] != "openai"
        || !result["runtimeWorkspaceRoots"]
            .as_array()
            .is_some_and(|roots| roots.len() == 1 && matches_project(&roots[0]))
        || !sandbox["writableRoots"]
            .as_array()
            .is_some_and(|roots| roots.iter().all(matches_project))
        || sandbox["excludeSlashTmp"] != true
        || sandbox["excludeTmpdirEnvVar"] != true
    {
        return Err(
            "Codex did not confirm this exact project as its only writable workspace.".into(),
        );
    }
    Ok(())
}

pub(super) fn receipt(kind: &str, body: &str) -> String {
    // UTF-8 bytes, not character count. Do not retain the original allocation.
    let end = body.floor_char_boundary(32_768);
    let suffix = if end < body.len() {
        "\n[truncated]"
    } else {
        ""
    };
    format!("{kind}\n{}{suffix}", &body[..end])
}

pub(super) fn item(method: &str, item: &Value) -> Result<String> {
    let status = item["status"].as_str().unwrap_or("unknown");
    match item["type"].as_str() {
        Some("commandExecution") if method == "item/started" => {
            Ok(receipt("Command", item["command"].as_str().ok_or(INVALID)?))
        }
        Some("commandExecution") => {
            let code = item["exitCode"]
                .as_i64()
                .map(|i| i.to_string())
                .unwrap_or_else(|| "unknown".into());
            let output = item["aggregatedOutput"].as_str().unwrap_or_default();
            Ok(receipt(
                "Result",
                &format!("{status} · exit {code}\n{output}"),
            ))
        }
        Some("fileChange") => {
            let mut text = status.to_owned();
            for change in item["changes"].as_array().ok_or(INVALID)? {
                text.push('\n');
                text.push_str(change["path"].as_str().ok_or(INVALID)?);
            }
            Ok(receipt("Files", &text))
        }
        _ => Err("Unexpected external tool in Codex workspace mode.".into()),
    }
}
