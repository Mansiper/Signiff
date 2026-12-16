//! MCP server over stdio. Each agent session spawns its own process; it works without the app.
//! Stdout carries the protocol: log to stderr only.

mod launch;
mod server;

use rmcp::{ServiceExt, transport::stdio};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let data_dir = signiff_core::paths::data_dir()?;
    // "Test connection" in the app waits for this; a failure must not stop the server.
    if let Err(error) = signiff_core::onboarding::mark_mcp_seen(&data_dir) {
        eprintln!("signiff-mcp: {error:#}");
    }
    let service = server::SigniffServer::new(data_dir).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
