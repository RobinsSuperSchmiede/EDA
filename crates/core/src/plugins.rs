//! Shell plugins (`plugins` in openshell.json).
//!
//! A plugin is any program that speaks MCP over stdio – so every existing MCP server is a
//! plugin. The shell starts it with the app, asks for its tools and offers each one as an app
//! function `<plugin>_<tool>`: agents (MCP, HTTP), the remote gateway and the frontend SDK can
//! call it, with the plugin's permission scope, approvals and the audit log. Plugins with
//! `events: true` receive the runtime's events as `notifications/openshell/event`.
//!
//! A plugin that exits is started again on its next call.

use anyhow::{anyhow, bail, Context, Result};
use openshell_config::{Permission, PluginConfig, Project};
use openshell_runtime::logs::LogStream;
use openshell_runtime::LogStore;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};

const PROTOCOL_VERSION: &str = "2025-03-26";
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// One tool of a plugin, as an app function.
#[derive(Debug, Clone)]
pub struct PluginTool {
    pub plugin: String,
    /// The tool's own name inside the plugin.
    pub tool: String,
    /// `<plugin>_<tool>`
    pub name: String,
    pub description: String,
    pub permission: Permission,
    pub input_schema: Value,
}

struct Conn {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    next_id: u64,
}

pub struct Plugin {
    cfg: PluginConfig,
    root: std::path::PathBuf,
    logs: Arc<LogStore>,
    conn: tokio::sync::Mutex<Option<Conn>>,
    tools: RwLock<Vec<PluginTool>>,
}

/// All plugins of the app.
#[derive(Default)]
pub struct Plugins {
    list: Vec<Arc<Plugin>>,
}

fn log_name(plugin: &str) -> String {
    format!("plugin:{plugin}")
}

impl Plugins {
    pub fn new(project: &Project, logs: Arc<LogStore>) -> Self {
        let list = project
            .config
            .plugins
            .iter()
            .map(|cfg| {
                Arc::new(Plugin {
                    cfg: cfg.clone(),
                    root: project.root.clone(),
                    logs: logs.clone(),
                    conn: tokio::sync::Mutex::new(None),
                    tools: RwLock::new(vec![]),
                })
            })
            .collect();
        Self { list }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Start every plugin and load its tools (errors are logged, the app starts anyway).
    pub async fn start_all(&self) {
        for p in &self.list {
            if let Err(e) = p.ensure().await {
                p.log(LogStream::System, format!("could not start: {e:#}"));
            }
        }
    }

    pub fn tools(&self) -> Vec<PluginTool> {
        self.list.iter().flat_map(|p| p.tools.read().unwrap().clone()).collect()
    }

    /// Call `<plugin>_<tool>` with `args`.
    pub async fn call(&self, tool: &PluginTool, args: Value) -> Result<Value, String> {
        let p = self.list.iter().find(|p| p.cfg.name == tool.plugin).ok_or("plugin not found")?;
        p.call(&tool.tool, args).await.map_err(|e| format!("{e:#}"))
    }

    /// Forward a runtime event to plugins that asked for events.
    pub async fn event(&self, event: &Value) {
        for p in self.list.iter().filter(|p| p.cfg.events) {
            let _ = p.notify("notifications/openshell/event", event.clone()).await;
        }
    }

    /// Status for `/v1/status` and `openshell status`.
    pub fn summary(&self) -> Vec<Value> {
        self.list
            .iter()
            .map(|p| {
                let tools: Vec<String> = p.tools.read().unwrap().iter().map(|t| t.name.clone()).collect();
                json!({
                    "name": p.cfg.name,
                    "description": p.cfg.description,
                    "permission": p.cfg.permission,
                    "running": p.conn.try_lock().map(|c| c.is_some()).unwrap_or(true),
                    "tools": tools,
                })
            })
            .collect()
    }
}

impl Plugin {
    fn log(&self, stream: LogStream, text: impl Into<String>) {
        self.logs.push(&log_name(&self.cfg.name), stream, text);
    }

    async fn spawn(&self) -> Result<Conn> {
        let cwd = match &self.cfg.cwd {
            Some(c) => self.root.join(c),
            None => self.root.clone(),
        };
        let mut env = BTreeMap::new();
        env.insert("OPENSHELL".to_string(), "1".to_string());
        env.insert("OPENSHELL_PLUGIN".to_string(), self.cfg.name.clone());
        env.insert("OPENSHELL_PROJECT_ROOT".to_string(), self.root.display().to_string());
        env.extend(self.cfg.env.clone());
        let mut cmd =
            openshell_runtime::process::build_command(&self.cfg.command, &self.cfg.args, &cwd, &env)?;
        cmd.stdin(std::process::Stdio::piped());
        let mut child =
            cmd.spawn().with_context(|| format!("cannot start `{}`", self.cfg.command.display()))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
        if let Some(err) = child.stderr.take() {
            // diagnostics of the plugin go to the app's logs
            let logs = self.logs.clone();
            let name = log_name(&self.cfg.name);
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    logs.push(&name, LogStream::Stderr, l);
                }
            });
        }
        Ok(Conn { child, stdin, lines: BufReader::new(stdout).lines(), next_id: 1 })
    }

    async fn send(conn: &mut Conn, msg: &Value) -> Result<()> {
        let mut line = serde_json::to_string(msg)?;
        line.push('\n');
        conn.stdin.write_all(line.as_bytes()).await?;
        conn.stdin.flush().await?;
        Ok(())
    }

    async fn request_on(conn: &mut Conn, method: &str, params: Value) -> Result<Value> {
        let id = conn.next_id;
        conn.next_id += 1;
        Self::send(conn, &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await?;
        let read = async {
            loop {
                let Some(line) = conn.lines.next_line().await? else { bail!("the plugin exited") };
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                if msg.get("id") != Some(&json!(id)) {
                    continue; // notifications and log lines of the plugin
                }
                if let Some(e) = msg.get("error") {
                    bail!("{}", e.get("message").and_then(|m| m.as_str()).unwrap_or("error"));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        };
        tokio::time::timeout(CALL_TIMEOUT, read).await.map_err(|_| anyhow!("`{method}` timed out"))?
    }

    /// Start (or restart) the plugin if needed and load its tools.
    async fn ensure(&self) -> Result<()> {
        let mut guard = self.conn.lock().await;
        if let Some(c) = guard.as_mut() {
            if c.child.try_wait().ok().flatten().is_none() {
                return Ok(());
            }
            self.log(LogStream::System, "exited; starting again");
        }
        let mut conn = self.spawn().await?;
        let init = Self::request_on(
            &mut conn,
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "openshell", "version": env!("CARGO_PKG_VERSION") },
            }),
        )
        .await
        .context("the plugin did not answer `initialize` (it must speak MCP on stdio)")?;
        Self::send(&mut conn, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await?;
        let list = Self::request_on(&mut conn, "tools/list", json!({})).await?;
        let allowed = self.cfg.tools.clone();
        let tools: Vec<PluginTool> = list
            .get("tools")
            .and_then(|t| t.as_array())
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let tool = t.get("name")?.as_str()?.to_string();
                if allowed.as_ref().is_some_and(|a| !a.contains(&tool)) {
                    return None;
                }
                let safe: String = tool
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                    .collect();
                Some(PluginTool {
                    plugin: self.cfg.name.clone(),
                    name: format!("{}_{}", self.cfg.name, safe.to_lowercase()),
                    description: t.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string(),
                    permission: self.cfg.permission,
                    input_schema: t
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object" })),
                    tool,
                })
            })
            .collect();
        let server = init.pointer("/serverInfo/name").and_then(|n| n.as_str()).unwrap_or("?");
        self.log(LogStream::System, format!("started ({server}), {} tool(s)", tools.len()));
        *self.tools.write().unwrap() = tools;
        *guard = Some(conn);
        Ok(())
    }

    async fn call(&self, tool: &str, args: Value) -> Result<Value> {
        self.ensure().await?;
        let mut guard = self.conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| anyhow!("the plugin is not running"))?;
        let result =
            match Self::request_on(conn, "tools/call", json!({ "name": tool, "arguments": args })).await {
                Ok(r) => r,
                Err(e) => {
                    // a broken connection: start again on the next call
                    *guard = None;
                    return Err(e);
                }
            };
        // MCP result: content blocks; a single JSON text block becomes plain JSON
        let text: Vec<String> = result
            .get("content")
            .and_then(|c| c.as_array())
            .into_iter()
            .flatten()
            .filter_map(|c| c.get("text").and_then(|t| t.as_str()).map(str::to_string))
            .collect();
        if result.get("isError").and_then(|e| e.as_bool()) == Some(true) {
            bail!("{}", text.join("\n"));
        }
        if let Some(structured) = result.get("structuredContent") {
            return Ok(structured.clone());
        }
        Ok(match text.as_slice() {
            [one] => serde_json::from_str(one).unwrap_or_else(|_| Value::String(one.clone())),
            _ => result,
        })
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let mut guard = self.conn.lock().await;
        let Some(conn) = guard.as_mut() else { return Ok(()) };
        Self::send(conn, &json!({ "jsonrpc": "2.0", "method": method, "params": params })).await
    }
}
