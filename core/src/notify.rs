//! "A review was published" messages from `signiff-mcp` to the running app.
//!
//! A user-only local socket (no TCP), plus a random token from a user-only file.
//! One JSON line per connection, answered with `ok` or `denied`.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{Listener, ListenerOptions, Name, Stream};
use serde::{Deserialize, Serialize};

pub const TOKEN_FILE_NAME: &str = "notify.token";

const MAX_MESSAGE_BYTES: u64 = 4096;
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize)]
struct Message {
    token: String,
    review_id: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    Delivered,
    /// Nothing is listening: the app is not running.
    NotRunning,
}

/// The app side of the socket.
pub struct Server {
    listener: Listener,
    token: String,
}

impl Server {
    pub fn bind(data_dir: &Path) -> Result<Self> {
        let token = load_or_create_token(data_dir)?;
        // A crashed app leaves its socket file behind. Only one app instance runs, so it is stale.
        #[cfg(unix)]
        let _ = std::fs::remove_file(socket_path(data_dir));
        let options = ListenerOptions::new().name(socket_name(data_dir)?);
        #[cfg(windows)]
        let options = {
            use interprocess::os::windows::local_socket::ListenerOptionsExt;
            use interprocess::os::windows::security_descriptor::SecurityDescriptor;
            // The default pipe ACL lets everyone read: restrict to the owner.
            let sddl = widestring::u16cstr!("D:P(A;;GA;;;OW)");
            options.security_descriptor(SecurityDescriptor::deserialize(sddl)?)
        };
        let listener = options
            .create_sync()
            .context("cannot open the notify socket")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                socket_path(data_dir),
                std::fs::Permissions::from_mode(0o600),
            )?;
        }
        Ok(Self { listener, token })
    }

    /// Blocks forever, calling `on_review` for every authenticated message.
    pub fn serve(self, on_review: impl Fn(i64) + Clone + Send + 'static) {
        for stream in self.listener.incoming() {
            let Ok(stream) = stream else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let token = self.token.clone();
            let on_review = on_review.clone();
            // A thread each, so a silent client cannot block the others.
            std::thread::spawn(move || handle(stream, &token, on_review));
        }
    }
}

fn handle(stream: Stream, token: &str, on_review: impl Fn(i64)) {
    let mut reader = BufReader::new(Read::take(stream, MAX_MESSAGE_BYTES));
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let message = serde_json::from_str::<Message>(&line)
        .ok()
        .filter(|m| m.token == token);
    let reply: &[u8] = if message.is_some() {
        b"ok\n"
    } else {
        b"denied\n"
    };
    let mut stream = reader.into_inner().into_inner();
    if let Some(message) = message {
        on_review(message.review_id);
    }
    let _ = stream.write_all(reply);
    let _ = stream.flush();
}

/// Tells the running app about a review.
pub fn send(data_dir: &Path, review_id: i64) -> Result<Delivery> {
    let Ok(mut stream) = Stream::connect(socket_name(data_dir)?) else {
        return Ok(Delivery::NotRunning);
    };
    let token = load_or_create_token(data_dir)?;
    let mut line = serde_json::to_string(&Message { token, review_id })?;
    line.push('\n');

    // Local sockets have no portable timeouts; a hung app must not hang the agent.
    let (done, reply) = mpsc::channel();
    std::thread::spawn(move || {
        let exchange = || -> std::io::Result<String> {
            stream.write_all(line.as_bytes())?;
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply)?;
            Ok(reply)
        };
        let _ = done.send(exchange());
    });
    match reply.recv_timeout(REPLY_TIMEOUT) {
        Ok(Ok(reply)) if reply.trim() == "ok" => Ok(Delivery::Delivered),
        Ok(Ok(_)) => bail!("the app rejected the notification"),
        Ok(Err(error)) => Err(error).context("the notification failed"),
        Err(_) => bail!("the app did not answer in time"),
    }
}

fn load_or_create_token(data_dir: &Path) -> Result<String> {
    let path = data_dir.join(TOKEN_FILE_NAME);
    for _ in 0..50 {
        match std::fs::read_to_string(&path) {
            Ok(token) if token.len() == 64 => return Ok(token),
            // Another process is writing it right now.
            Ok(_) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut bytes = [0u8; 32];
                getrandom::fill(&mut bytes).context("no random source")?;
                let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                match options.open(&path) {
                    Ok(mut file) => {
                        file.write_all(token.as_bytes())?;
                        return Ok(token);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    bail!(
        "{} is damaged; delete it and restart Signiff",
        path.display()
    )
}

#[cfg(unix)]
fn socket_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("notify.sock")
}

#[cfg(unix)]
fn socket_name(data_dir: &Path) -> Result<Name<'static>> {
    use interprocess::local_socket::GenericFilePath;
    Ok(socket_path(data_dir).to_fs_name::<GenericFilePath>()?)
}

#[cfg(windows)]
fn socket_name(data_dir: &Path) -> Result<Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;
    // Pipes share one namespace, so the name depends on the data directory (FNV-1a).
    let hash = data_dir
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    Ok(format!("signiff-{hash:016x}").to_ns_name::<GenericNamespaced>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(data_dir: &Path) -> mpsc::Receiver<i64> {
        let server = Server::bind(data_dir).unwrap();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || server.serve(move |id| sender.send(id).unwrap()));
        receiver
    }

    #[test]
    fn reports_a_closed_app() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(send(dir.path(), 1).unwrap(), Delivery::NotRunning);
    }

    #[test]
    fn delivers_to_a_running_app() {
        let dir = tempfile::tempdir().unwrap();
        let received = start(dir.path());

        assert_eq!(send(dir.path(), 7).unwrap(), Delivery::Delivered);
        assert_eq!(received.recv_timeout(REPLY_TIMEOUT).unwrap(), 7);
    }

    #[test]
    fn rejects_a_wrong_token() {
        let dir = tempfile::tempdir().unwrap();
        let received = start(dir.path());
        std::fs::write(dir.path().join(TOKEN_FILE_NAME), "0".repeat(64)).unwrap();

        assert!(send(dir.path(), 7).is_err());
        assert!(received.try_recv().is_err());
    }
}
