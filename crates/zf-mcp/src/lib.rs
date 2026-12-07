//! MCP stdio server that exposes every leaf subcommand of a clap CLI as a tool.
//!
//! Tools are derived from a `clap::Command` at runtime ([`tools_from_clap`]), so commands added to
//! the CLI later become tools without touching this crate. A tool call runs the CLI itself as a
//! child process (`<exe> <base args> <subcommand path> <args>`) and returns the result envelope it
//! prints on stdout, so tool results are exactly the CLI envelopes.

mod server;
mod tools;

pub use server::{Resource, Server};
pub use tools::{Kind, Param, ToolDef, tools_from_clap};
