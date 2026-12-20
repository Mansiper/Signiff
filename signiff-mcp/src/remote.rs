//! Optional network mode: `signiff-mcp --listen <addr>` serves MCP over streamable HTTP so
//! agents on other machines can publish reviews. Every request needs the bearer token; without
//! `--listen` nothing here runs (stdio stays the default, without auth).

use std::convert::Infallible;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};

use crate::server::SigniffServer;

const TOKEN_FILE: &str = "remote-token";
const TOKEN_ENV: &str = "SIGNIFF_REMOTE_TOKEN";
/// Slows down guessing: a wrong token is answered after this pause.
const WRONG_TOKEN_DELAY: Duration = Duration::from_millis(500);

/// The token: `SIGNIFF_REMOTE_TOKEN`, else the file `remote-token` in the data directory
/// (created on first use; not the token of the local app socket).
pub fn load_or_create_token(data_dir: &Path) -> Result<String> {
    if let Ok(token) = std::env::var(TOKEN_ENV) {
        let token = token.trim().to_owned();
        if token.len() < 16 {
            bail!("{TOKEN_ENV} must have at least 16 characters");
        }
        return Ok(token);
    }
    let path = data_dir.join(TOKEN_FILE);
    match std::fs::read_to_string(&path) {
        Ok(token) if token.trim().len() >= 16 => return Ok(token.trim().to_owned()),
        Ok(_) => bail!(
            "{} is damaged; delete it to get a new token",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("no random source")?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&path)?.write_all(token.as_bytes())?;
    Ok(token)
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn authorized(request: &Request<hyper::body::Incoming>, token: &str) -> bool {
    request
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|given| same(given.trim().as_bytes(), token.as_bytes()))
}

fn unauthorized() -> Response<BoxBody<Bytes, Infallible>> {
    let mut response = Response::new(
        Full::new(Bytes::from_static(b"unauthorized"))
            .map_err(|never| match never {})
            .boxed(),
    );
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response.headers_mut().insert(
        hyper::header::WWW_AUTHENTICATE,
        "Bearer".parse().expect("static header"),
    );
    response
}

pub async fn serve(data_dir: std::path::PathBuf, listen: SocketAddr) -> Result<()> {
    let token = Arc::new(load_or_create_token(&data_dir)?);
    let factory_dir = data_dir.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(SigniffServer::new_remote(factory_dir.clone())),
        Arc::new(LocalSessionManager::default()),
        // The bearer token protects the port, so the loopback-only Host check is off.
        StreamableHttpServerConfig::default().disable_allowed_hosts(),
    );
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    eprintln!(
        "signiff-mcp: listening on http://{listen}/ (bearer token: {TOKEN_ENV} or {TOKEN_FILE} in the data directory)"
    );
    if !listen.ip().is_loopback() {
        eprintln!(
            "signiff-mcp: the traffic is not encrypted; put TLS (a reverse proxy or tunnel) in front of a public port"
        );
    }
    loop {
        let (stream, _) = listener.accept().await?;
        let mcp = mcp.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                let mcp = mcp.clone();
                let token = token.clone();
                async move {
                    if !authorized(&request, &token) {
                        tokio::time::sleep(WRONG_TOKEN_DELAY).await;
                        return Ok::<_, Infallible>(unauthorized());
                    }
                    Ok(mcp.handle(request).await)
                }
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service);
            if let Err(error) = connection.await {
                eprintln!("signiff-mcp: connection: {error}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_compare_exactly() {
        assert!(same(b"abcdef", b"abcdef"));
        assert!(!same(b"abcdef", b"abcdeg"));
        assert!(!same(b"abcdef", b"abcde"));
        assert!(!same(b"", b"a"));
    }

    #[test]
    fn token_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_token(dir.path()).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(load_or_create_token(dir.path()).unwrap(), first);
    }

    #[test]
    fn a_damaged_token_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(TOKEN_FILE), "short").unwrap();
        assert!(load_or_create_token(dir.path()).is_err());
    }
}
