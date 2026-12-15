//! A server-authorized direct coding turn. Keep the workspace policy at both
//! protocol boundaries: app-server prepares a thread before turn overrides are
//! applied. A stricter turn must not quietly repair a broader negotiation.
pub(super) mod output;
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
    // Name the first requirement the effective configuration cannot attest.
    // Missing fields are not proof that a feature is enabled. Never copy a
    // project value (endpoint, command, paths, environment) into the error.
    let check: &'static str = if !c.is_object() {
        "Check that your Codex CLI can report project settings."
    } else if c["model_provider"] != "openai"
        || !c["model_providers"]["openai"].is_null()
        || !c["openai_base_url"].is_null()
        || !c["chatgpt_base_url"].is_null()
            && c["chatgpt_base_url"] != "https://chatgpt.com/backend-api/"
        || !c["experimental_thread_store_endpoint"].is_null()
    {
        "Check that the Codex project uses the built-in OpenAI provider without custom endpoints."
    } else if !c["notify"].is_null() || c["features"]["hooks"] != false {
        "Check the Codex project settings for hooks or notification commands. Project edits require both to be off."
    } else if c["allow_login_shell"] != false
        || shell["inherit"] != "core"
        || shell["ignore_default_excludes"] != false
        || shell["experimental_use_profile"] != false
        || (!shell["set"].is_null() && !shell["set"].as_object().is_some_and(|m| m.is_empty()))
    {
        "Check the Codex shell settings. Use the core environment with default exclusions, no login shell and no overrides."
    } else if c["web_search"] != "disabled"
        || c["features"]["apps"] != false
        || c["features"]["multi_agent"] != false
    {
        "Check that web search, apps and multi-agent mode are off in the Codex project settings."
    } else if !c["plugins"].is_null()
        && !c["plugins"]
            .as_object()
            .is_some_and(|plugins| plugins.values().all(|p| p["enabled"] == false))
    {
        "Check that no plugins are enabled for this Codex project."
    } else if !c["mcp_servers"].as_object().is_some_and(|v| v.is_empty()) {
        "Check that the Codex project settings contain no MCP servers."
    } else if limits["network_access"] != false {
        "Check that network access is off for sandboxed Codex commands."
    } else if limits["exclude_slash_tmp"] != true
        || limits["exclude_tmpdir_env_var"] != true
        || !limits["writable_roots"]
            .as_array()
            .is_some_and(Vec::is_empty)
    {
        "Check Codex sandbox write access. Only the project may be writable, not shared temp folders or extra roots."
    } else {
        return Ok(());
    };
    Err(format!("Project edits blocked. No turn was sent. {check}"))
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

const RECEIPT_LIMIT: usize = 32_768;

pub(super) fn receipt(kind: &str, body: &str) -> String {
    // UTF-8 bytes, not character count. Do not retain the original allocation.
    let end = body.floor_char_boundary(RECEIPT_LIMIT);
    let suffix = if end < body.len() {
        "\n[truncated]"
    } else {
        ""
    };
    format!("{kind}\n{}{suffix}", &body[..end])
}

// Turn-local numbers connect command output to its result, even when two
// commands interleave. Never put the raw native item ID in a transcript.
#[derive(Default)]
pub(super) struct Commands {
    numbers: HashMap<String, Option<usize>>,
    last_output: Option<String>,
}

impl Commands {
    fn number(&mut self, id: &Value, event: &str) -> String {
        let Some(id) = id.as_str().filter(|s| s.len() <= 512 && valid(s)) else {
            return "unknown".into();
        };
        // Tombstones prevent a late delta or reused ID from being stamped
        // as an older command. Never guess based on "last command started".
        if let Some(slot) = self.numbers.get_mut(id) {
            let value = match event {
                "output" => *slot,
                "item/completed" => slot.take(),
                _ => {
                    *slot = None;
                    None
                }
            };
            return value.map_or_else(|| "unknown".into(), |n| format!("#{n}"));
        }
        if self.numbers.len() >= 1024 || event == "output" {
            return "unknown".into();
        }
        let number = self.numbers.len() + 1;
        self.numbers
            .insert(id.into(), (event == "item/started").then_some(number));
        format!("#{number}")
    }

    pub(super) fn item(&mut self, project: &Path, method: &str, item: &Value) -> Result<String> {
        let status = item["status"]
            .as_str()
            .filter(|s| matches!(*s, "inProgress" | "completed" | "failed" | "declined"))
            .unwrap_or("unknown");
        match item["type"].as_str() {
            Some("commandExecution") => {
                let number = self.number(&item["id"], method);
                let cwd = directory(project, &item["cwd"]).unwrap_or("unknown");
                if method == "item/started" {
                    let command = item["command"].as_str().ok_or(INVALID)?;
                    return Ok(receipt(
                        "Command",
                        &format!("{number} · {command}\ncwd: {cwd}"),
                    ));
                }
                let code = item["exitCode"]
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| "unknown".into());
                let duration = item["durationMs"]
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .map(|n| format!("{n} ms"))
                    .unwrap_or_else(|| "duration unknown".into());
                let output = item["aggregatedOutput"].as_str().unwrap_or_default();
                Ok(receipt(
                    "Result",
                    &format!(
                        "{number} · {status} · exit {code} · {duration}\ncwd: {cwd}\n{output}"
                    ),
                ))
            }
            Some("fileChange") => {
                let mut text = status.to_owned();
                let changes = item["changes"].as_array().ok_or(INVALID)?;
                if changes.iter().any(|row| !row["path"].is_string()) {
                    return Err(INVALID.into());
                }
                // Bound filesystem metadata checks. Never clip to a different
                // looking path, or fall back to a raw host path on failure.
                for (n, change) in changes.iter().enumerate() {
                    let label = (n < 128).then(|| {
                        change_label(project, change).unwrap_or_else(|| "[unknown file]".into())
                    });
                    match label {
                        Some(line)
                            if text.len() + line.len() + 1 + "\n[truncated]".len()
                                <= RECEIPT_LIMIT =>
                        {
                            text.push('\n');
                            text.push_str(&line);
                        }
                        _ => {
                            text.push_str("\n[truncated]");
                            break;
                        }
                    }
                }
                Ok(receipt("Files", &text))
            }
            _ => Err("Unexpected external tool in Codex workspace mode.".into()),
        }
    }
}

// The display-only read-only and workspace projections use the same
// validation for both ends of a move. Neither grants access to a path.
pub(super) fn change_paths<'a>(
    project: &Path,
    source: &'a Value,
) -> Option<(&'a str, &'a str, Option<&'a str>)> {
    let path = file(project, &source["path"])?;
    let kind = &source["kind"];
    let action = kind["type"]
        .as_str()
        .filter(|s| matches!(*s, "add" | "delete" | "update"))?;
    let moved = if kind["move_path"].is_null() {
        None
    } else {
        if action != "update" {
            return None;
        }
        Some(file(project, &kind["move_path"])?)
    };
    Some((path, action, moved))
}

fn change_label(project: &Path, source: &Value) -> Option<String> {
    let (path, _, moved) = change_paths(project, source)?;
    // Do not let a file name masquerade as a move or another row.
    for part in std::iter::once(path).chain(moved) {
        if part.contains(['→', '\u{2028}', '\u{2029}'])
            || matches!(part, "[truncated]" | "[unknown file]")
        {
            return None;
        }
    }
    Some(match moved {
        Some(new) => format!("{path} → {new}"),
        None => path.to_owned(),
    })
}

// The CLI supplies a directory, not a label. Do not expose host paths,
// follow aliases, or invent project-relative breadcrumbs for ambiguous input.
// This is display only; it never participates in authorization.
pub(super) fn directory<'a>(project: &Path, cwd: &'a Value) -> Option<&'a str> {
    display_path(project, cwd, false)
}

// A reported add, move or deletion can name a file that does not exist.
// Treat the name as a label only, and reject aliases on either side.
pub(super) fn file<'a>(project: &Path, path: &'a Value) -> Option<&'a str> {
    display_path(project, path, true)
}

fn display_path<'a>(project: &Path, value: &'a Value, file: bool) -> Option<&'a str> {
    let raw = value.as_str().filter(|s| valid(s))?;
    let path = Path::new(raw);
    let tail = path.strip_prefix(project).ok();
    // The Windows CLI may return legacy C:\ paths for canonical \\?\C:\ roots.
    #[cfg(windows)]
    let tail = tail.or_else(|| {
        let legacy = Path::new(project.to_str()?.strip_prefix(r"\\?\")?);
        if !legacy.is_absolute() {
            return None;
        }
        path.strip_prefix(legacy).ok()
    });
    let tail = tail.or_else(|| (file && path.is_relative()).then_some(path))?;
    if tail.components().count() > 24 || project.canonicalize().ok()? != project {
        return None;
    }
    let mut probe = project.to_owned();
    let mut parts = tail.components().peekable();
    let mut missing = false;
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(name) = part else {
            return None;
        };
        if file {
            let name = name.to_str()?;
            if name.contains([':', '\\']) || name.ends_with(['.', ' ']) || name.chars().any(|c|
                matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')) {
                return None;
            }
        }
        if missing {
            continue;
        }
        probe.push(name);
        // Check each component before descending; do not follow links.
        let info = match probe.symlink_metadata() {
            Ok(info) => info,
            Err(e) if file && e.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
                continue;
            }
            Err(_) => return None,
        };
        if file && parts.peek().is_none() {
            if !info.is_file() {
                return None;
            }
        } else if !info.is_dir() {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
    }
    if tail.as_os_str().is_empty() {
        (!file).then_some(".")
    } else {
        tail.to_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_hide_ambiguous_moves_and_bound_path_probes_without_cutting_names() {
        let project = std::env::current_dir().unwrap().canonicalize().unwrap();
        for change in [
            json!({"path":"name → spoof","kind":{"type":"update"}}),
            json!({"path":"name\u{2028}spoof","kind":{"type":"add"}}),
            json!({"path":"normal","kind":{"type":"update","move_path":project.parent()}}),
            json!({"path":"normal","kind":{"type":"delete","move_path":"other"}}),
            json!({"path":"normal","kind":{"type":"unknown"}}),
        ] {
            assert!(change_label(&project, &change).is_none());
        }
        let mut changes = vec![json!({"path":"demo β.txt","kind":{"type":"add"}}); 130];
        let observed = Commands::default()
            .item(
                &project,
                "item/completed",
                &json!({
                    "type":"fileChange","status":"completed","changes":changes
                }),
            )
            .unwrap();
        assert_eq!(
            observed,
            format!(
                "Files\ncompleted{}\n[truncated]",
                "\ndemo β.txt".repeat(128)
            )
        );
        changes.push(json!({"path":false}));
        assert!(Commands::default()
            .item(
                &project,
                "item/started",
                &json!({"type":"fileChange","changes":changes})
            )
            .is_err());
    }

    #[test]
    fn unknown_and_late_output_is_never_attributed_to_another_command() {
        let mut c = Commands::default();
        let id = json!("private-native-id");
        assert_eq!(c.number(&id, "output"), "unknown");
        assert_eq!(c.number(&id, "item/started"), "#1");
        assert_eq!(c.number(&id, "output"), "#1");
        assert_eq!(c.number(&id, "item/completed"), "#1");
        assert_eq!(c.number(&id, "output"), "unknown");
        assert_eq!(c.number(&id, "item/started"), "unknown");
        assert_eq!(c.number(&Value::Null, "output"), "unknown");
        assert_eq!(c.number(&json!("new"), "item/started"), "#2");
        assert_eq!(Commands::default().number(&id, "item/started"), "#1");
    }

    #[test]
    fn no_absolute_or_nonexistent_directory_breadcrumb() {
        let project = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(directory(&project, &json!(project)), Some("."));
        for invalid in [
            Value::Null,
            json!("."),
            json!(project.parent()),
            json!(project.join("..")),
            json!(project.join("Cargo.toml")),
            json!(project.join("does-not-exist-in-this-checkout")),
        ] {
            assert!(directory(&project, &invalid).is_none());
        }
    }
}
