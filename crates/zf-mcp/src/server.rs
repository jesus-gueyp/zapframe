//! The rmcp server: tools/list from [`ToolDef`]s, tools/call by running the CLI as a child.

use crate::tools::ToolDef;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListResourcesResult,
    ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
    ReadResourceResult, Resource as McpResource, ResourceContents, ServerCapabilities,
    ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use zf_core::{Envelope, Issue};

/// A read-only resource whose content is the `data` of one CLI call (e.g. a JSON Schema).
#[derive(Debug, Clone)]
pub struct Resource {
    pub uri: String,
    pub name: String,
    pub description: String,
    /// argv after the base args, e.g. `["schema", "scene"]`.
    pub argv: Vec<String>,
}

/// An MCP server that runs `exe` for every tool call.
#[derive(Clone)]
pub struct Server {
    inner: Arc<Inner>,
}

struct Inner {
    name: String,
    version: String,
    instructions: String,
    exe: PathBuf,
    base_args: Vec<String>,
    tools: Vec<ToolDef>,
    resources: Vec<Resource>,
}

impl Server {
    /// `base_args` go before every subcommand path, e.g. `["--json"]`.
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        instructions: impl Into<String>,
        exe: PathBuf,
        base_args: Vec<String>,
        tools: Vec<ToolDef>,
        resources: Vec<Resource>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                name: name.into(),
                version: version.into(),
                instructions: instructions.into(),
                exe,
                base_args,
                tools,
                resources,
            }),
        }
    }

    pub fn tools(&self) -> &[ToolDef] {
        &self.inner.tools
    }

    /// Serve over stdin/stdout until the client closes stdin. Nothing else may write to stdout.
    pub fn serve_stdio(self) -> std::io::Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async move {
            let running = self
                .serve(rmcp::transport::stdio())
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            running
                .waiting()
                .await
                .map(|_| ())
                .map_err(|e| std::io::Error::other(e.to_string()))
        })
    }

    /// Run the CLI with `argv` and return its envelope and whether it failed (`ok` false or a
    /// non-zero exit). Output that is not an envelope becomes an `mcp.child_output` error.
    async fn run_cli(&self, argv: &[String]) -> (Value, bool) {
        let out = tokio::process::Command::new(&self.inner.exe)
            .args(&self.inner.base_args)
            .args(argv)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await;
        let out = match out {
            Ok(o) => o,
            Err(e) => {
                return (
                    error_envelope(Issue::new(
                        "mcp.spawn",
                        "",
                        format!("cannot run {}: {e}", self.inner.exe.display()),
                        "check that the zapframe binary is still installed at that path",
                    )),
                    true,
                );
            }
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        match serde_json::from_str::<Value>(stdout.trim()) {
            Ok(env) if env.get("ok").is_some_and(Value::is_boolean) => {
                let failed = env["ok"] != Value::Bool(true) || !out.status.success();
                (env, failed)
            }
            _ => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let tail: Vec<&str> = stderr.lines().rev().take(20).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                (
                    error_envelope(Issue::new(
                        "mcp.child_output",
                        "",
                        format!(
                            "`{}` exited with {} without a result envelope: {}",
                            argv.join(" "),
                            out.status,
                            tail.join("\n")
                        ),
                        "run the same command in a shell with --json to see the full output",
                    )),
                    true,
                )
            }
        }
    }
}

fn error_envelope(issue: Issue) -> Value {
    serde_json::to_value(Envelope::<Value> {
        ok: false,
        data: None,
        errors: vec![issue],
        warnings: Vec::new(),
    })
    .expect("envelope serializes")
}

fn tool_result(env: Value, failed: bool) -> CallToolResult {
    if failed {
        CallToolResult::structured_error(env)
    } else {
        CallToolResult::structured(env)
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let caps = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .build();
        ServerConfig::new(caps)
            .with_instructions(self.inner.instructions.clone())
            .with_server_info(Implementation::new(
                self.inner.name.clone(),
                self.inner.version.clone(),
            ))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let tools = self
            .inner
            .tools
            .iter()
            .map(|t| Tool::new(t.name.clone(), t.description.clone(), t.input_schema()))
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let Some(tool) = self.inner.tools.iter().find(|t| t.name == request.name) else {
            return Err(McpError::invalid_params(
                format!("unknown tool `{}`", request.name),
                None,
            ));
        };
        let args = request.arguments.unwrap_or_default();
        let argv = match tool.argv(&args) {
            Ok(argv) => argv,
            Err(issue) => return Ok(tool_result(error_envelope(issue), true).into()),
        };
        let (env, failed) = self.run_cli(&argv).await;
        Ok(tool_result(env, failed).into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let resources = self
            .inner
            .resources
            .iter()
            .map(|r| {
                McpResource::new(r.uri.clone(), r.name.clone())
                    .with_description(r.description.clone())
                    .with_mime_type("application/schema+json")
            })
            .collect();
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let Some(res) = self.inner.resources.iter().find(|r| r.uri == request.uri) else {
            return Err(McpError::resource_not_found(
                format!("unknown resource `{}`", request.uri),
                None,
            ));
        };
        let (env, failed) = self.run_cli(&res.argv).await;
        if failed {
            return Err(McpError::internal_error(
                format!("reading `{}` failed", res.uri),
                Some(env),
            ));
        }
        let text = serde_json::to_string_pretty(&env["data"]).expect("json serializes");
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(text, res.uri.clone()).with_mime_type("application/schema+json"),
        ])
        .into())
    }
}
