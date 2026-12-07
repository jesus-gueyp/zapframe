//! `zapframe mcp`: the MCP stdio server exposing the CLI operations as tools.
//!
//! Tools are derived from the clap definition at runtime, one per leaf subcommand
//! (`zapframe_<path joined by _>`), and every call runs `zapframe --json <path> <args>` as a child
//! process, so a tool result is exactly the CLI envelope. The JSON Schemas are also served as
//! resources `zapframe://schema/<name>`. stdout is the protocol channel: nothing else prints there.

use clap::{Args, CommandFactory};
use std::process::ExitCode;
use zf_mcp::{Resource, Server, ToolDef};

#[derive(Args)]
pub struct McpArgs {}

const INSTRUCTIONS: &str = "zapframe turns a human message into a vertical pixel-art video. \
Start with the `zapframe` skill when your runtime has it, otherwise call `zapframe_doctor` first \
to check the dependencies. Every tool returns the CLI result envelope {ok, data, errors, warnings}; \
when ok is false, fix the input using each error's `hint` and call again. JSON Schemas of the \
formats are available from `zapframe_schema` and as resources zapframe://schema/<name>.";

/// Subcommands that are not tools: `mcp` itself would nest a server inside a tool call; `agents`
/// edits the user's global runtime configuration and `delegate` launches another agent headlessly,
/// both of which stay explicit CLI actions the person runs, never something a model calls.
const EXCLUDED: &[&str] = &["mcp", "agents", "delegate"];

/// One tool per leaf subcommand of the CLI.
pub fn tools() -> Vec<ToolDef> {
    zf_mcp::tools_from_clap(&crate::Cli::command(), EXCLUDED)
}

/// One resource per schema name accepted by `zapframe schema`.
fn schema_resources() -> Vec<Resource> {
    let cli = crate::Cli::command();
    let Some(schema) = cli.find_subcommand("schema") else {
        return Vec::new();
    };
    schema
        .get_positionals()
        .flat_map(|a| a.get_possible_values())
        .map(|v| {
            let name = v.get_name().to_string();
            Resource {
                uri: format!("zapframe://schema/{name}"),
                name: format!("{name} schema"),
                description: format!("JSON Schema of the zapframe `{name}` format"),
                argv: vec!["schema".into(), name],
            }
        })
        .collect()
}

pub fn run(_args: McpArgs) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: cannot locate the zapframe binary: {e}");
            return ExitCode::from(1);
        }
    };
    let server = Server::new(
        "zapframe",
        env!("CARGO_PKG_VERSION"),
        INSTRUCTIONS,
        exe,
        vec!["--json".into()],
        tools(),
        schema_resources(),
    );
    match server.serve_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: mcp server: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_leaf_command_is_a_tool_except_mcp() {
        let names: Vec<String> = tools().into_iter().map(|t| t.name).collect();
        for want in [
            "zapframe_doctor",
            "zapframe_schema",
            "zapframe_validate",
            "zapframe_render",
            "zapframe_draft",
            "zapframe_sprite_preview",
            "zapframe_sprite_import",
        ] {
            assert!(names.iter().any(|n| n == want), "{want} missing: {names:?}");
        }
        assert!(!names.iter().any(|n| n == "zapframe_mcp"));
        assert!(!names.iter().any(|n| n.ends_with("_help")));
    }

    #[test]
    fn schema_resources_follow_the_schema_enum() {
        let uris: Vec<String> = schema_resources().into_iter().map(|r| r.uri).collect();
        assert!(
            uris.contains(&"zapframe://schema/scene".to_string()),
            "{uris:?}"
        );
        assert!(uris.contains(&"zapframe://schema/envelope".to_string()));
    }
}
