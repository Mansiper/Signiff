//! MCP server over stdio. Each agent session spawns its own process; it works without the app.
//! Stdout carries the protocol: log to stderr only.

mod launch;
mod remote;
mod server;

use rmcp::{ServiceExt, transport::stdio};

#[tokio::main(flavor = "multi_thread")]
async fn main() -> anyhow::Result<()> {
    let data_dir = signiff_core::paths::data_dir()?;
    // `--listen <addr>`: serve over HTTP with a bearer token instead of stdio (see `remote`).
    let mut args = std::env::args().skip(1);
    if let Some(flag) = args.next() {
        anyhow::ensure!(
            flag == "--listen",
            "unknown argument {flag}; use --listen <addr:port>"
        );
        let addr = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("--listen needs <addr:port>"))?;
        return remote::serve(data_dir, addr.parse()?).await;
    }
    // "Test connection" in the app waits for this; a failure must not stop the server.
    if let Err(error) = signiff_core::onboarding::mark_mcp_seen(&data_dir) {
        eprintln!("signiff-mcp: {error:#}");
    }
    let service = server::SigniffServer::new(data_dir).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
