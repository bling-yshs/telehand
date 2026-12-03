//! The MCP servers of Claude Code's user scope: the top-level `mcpServers` of
//! `~/.claude.json` (`$CLAUDE_CONFIG_DIR/.claude.json` when that is set).

use std::{collections::BTreeMap, path::PathBuf};

use serde_json::Value;

/// Where Claude Code keeps its user-scope configuration.
pub fn default_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir).join(".claude.json"));
    }
    dirs::home_dir().map(|home| home.join(".claude.json"))
}

/// How to reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

/// One configured server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerDef {
    /// The transport type as configured (`stdio`, `http`, `sse`, ...).
    pub kind: String,
    /// How to reach it, or why it cannot be used.
    pub transport: Result<Transport, String>,
}

/// Parse the servers of a `.claude.json`. `env` looks up the environment
/// variables that `${VAR}` and `${VAR:-default}` expand to.
pub fn parse(
    text: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, ServerDef>, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let mut servers = BTreeMap::new();
    let Some(entries) = root.get("mcpServers") else {
        return Ok(servers);
    };
    let entries = entries
        .as_object()
        .ok_or_else(|| "mcpServers is not an object".to_string())?;
    for (name, value) in entries {
        servers.insert(name.clone(), server_def(value, env));
    }
    Ok(servers)
}

fn server_def(value: &Value, env: &dyn Fn(&str) -> Option<String>) -> ServerDef {
    let kind = match value.get("type").and_then(Value::as_str) {
        Some(kind) => kind.to_string(),
        None if value.get("url").is_some() => "http".to_string(),
        None => "stdio".to_string(),
    };
    let transport = match kind.as_str() {
        "stdio" => stdio(value, env),
        "http" => http(value, env),
        "sse" => Err("the SSE transport is not supported".to_string()),
        other => Err(format!("the '{other}' transport is not supported")),
    };
    ServerDef { kind, transport }
}

fn stdio(value: &Value, env: &dyn Fn(&str) -> Option<String>) -> Result<Transport, String> {
    let mut missing = Vec::new();
    let command = value
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty())
        .ok_or_else(|| "no command is configured".to_string())?;
    let command = expand(command, env, &mut missing);
    let args = strings(value.get("args"), "args")?
        .iter()
        .map(|arg| expand(arg, env, &mut missing))
        .collect();
    let env_vars = string_map(value.get("env"), "env")?
        .into_iter()
        .map(|(name, val)| (name, expand(&val, env, &mut missing)))
        .collect();
    check_missing(missing)?;
    Ok(Transport::Stdio {
        command,
        args,
        env: env_vars,
    })
}

fn http(value: &Value, env: &dyn Fn(&str) -> Option<String>) -> Result<Transport, String> {
    let mut missing = Vec::new();
    let url = value
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| "no url is configured".to_string())?;
    let url = expand(url, env, &mut missing);
    let headers = string_map(value.get("headers"), "headers")?
        .into_iter()
        .map(|(name, val)| (name, expand(&val, env, &mut missing)))
        .collect();
    check_missing(missing)?;
    Ok(Transport::Http { url, headers })
}

fn check_missing(missing: Vec<String>) -> Result<(), String> {
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "missing environment variables: {}",
            missing.join(", ")
        ))
    }
}

fn strings(value: Option<&Value>, field: &str) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => Ok(s.clone()),
                Value::Number(n) => Ok(n.to_string()),
                Value::Bool(b) => Ok(b.to_string()),
                _ => Err(format!("{field} must be a list of strings")),
            })
            .collect(),
        Some(_) => Err(format!("{field} must be a list of strings")),
    }
}

fn string_map(value: Option<&Value>, field: &str) -> Result<BTreeMap<String, String>, String> {
    match value {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, item)| match item {
                Value::String(s) => Ok((name.clone(), s.clone())),
                Value::Number(n) => Ok((name.clone(), n.to_string())),
                Value::Bool(b) => Ok((name.clone(), b.to_string())),
                _ => Err(format!("{field} must map names to strings")),
            })
            .collect(),
        Some(_) => Err(format!("{field} must map names to strings")),
    }
}

/// Expand `${VAR}` and `${VAR:-default}` as Claude Code does. Variables that
/// are unset and have no default are added to `missing`.
fn expand(input: &str, env: &dyn Fn(&str) -> Option<String>, missing: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        match (env(name), default) {
            (Some(value), Some(default)) if value.is_empty() => out.push_str(default),
            (Some(value), _) => out.push_str(&value),
            (None, Some(default)) => out.push_str(default),
            (None, None) => {
                if !missing.iter().any(|m| m == name) {
                    missing.push(name.to_string());
                }
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}
