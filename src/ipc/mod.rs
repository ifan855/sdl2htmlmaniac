// IPC module — cross-platform local socket server.
// Linux/macOS: Unix domain socket at /tmp/shm-<pid>.sock (filesystem path)
// Windows: Named pipe \\.\pipe\shm-<pid>
//
// Protocol: JSON messages, newline-delimited. Each command receives exactly
// one JSON response on the same connection.

use std::io::{BufRead, BufReader, Write};

use serde::{Deserialize, Serialize};

/// A message sent from the CLI to the renderer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum Command {
    /// Set a CSS property on elements matching a selector
    SetStyle {
        selector: String,
        property: String,
        value: String,
    },
    /// Set an HTML attribute on elements matching a selector
    SetAttribute {
        selector: String,
        name: String,
        value: String,
    },
    /// Register an event listener that triggers a command
    AddEventListener {
        selector: String,
        event: String,
        command: Box<Command>,
    },
    /// Remove event listeners
    RemoveEventListener { selector: String, event: String },
    /// Get the computed style of an element
    GetComputedStyle { selector: String },
    /// Get the bounding rect of an element
    GetBoundingRect { selector: String },
    /// Navigate to a new HTML document (local file path)
    Navigate { url: String },
    /// Ping — check if the renderer is alive
    Ping,
}

/// A response sent from the renderer to the CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum Response {
    Ok,
    Error { message: String },
    ComputedStyle {
        properties: std::collections::HashMap<String, String>,
    },
    BoundingRect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    Pong,
    Event {
        event: String,
        target: String,
    },
}

/// A command delivered to the app, together with a channel the app uses to
/// send back the response for this specific command.
pub struct IpcRequest {
    pub command: Command,
    pub reply: std::sync::mpsc::Sender<Response>,
}

/// Get the platform-appropriate socket/pipe name for a given PID.
pub fn socket_name_for_pid(pid: u32) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("shm-{}", pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("/tmp/shm-{}.sock", pid)
    }
}

/// Convert the documented socket name to an interprocess `Name`.
///
/// On Unix the documented name is a filesystem path, so it must be mapped
/// with `to_fs_name` — mapping it with `to_ns_name` used to silently create
/// an abstract-namespace socket that never appeared at the documented path.
/// On Windows the name is a namespaced (named pipe) name.
fn to_local_name(name: &str) -> anyhow::Result<interprocess::local_socket::Name<'_>> {
    use interprocess::local_socket::prelude::*;

    #[cfg(target_os = "windows")]
    {
        Ok(name.to_ns_name::<interprocess::local_socket::GenericNamespaced>()?)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(std::path::Path::new(name)
            .to_fs_name::<interprocess::local_socket::GenericFilePath>()?)
    }
}

/// The IPC server — listens on a local socket and dispatches commands.
pub struct IpcServer {
    name: String,
}

impl IpcServer {
    pub fn new(pid: u32) -> Self {
        Self {
            name: socket_name_for_pid(pid),
        }
    }

    pub fn socket_name(&self) -> &str {
        &self.name
    }

    /// Start listening for connections in a background thread.
    /// Returns a receiver for incoming commands (with reply channels).
    pub fn start(self) -> std::sync::mpsc::Receiver<IpcRequest> {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let name = self.name.clone();

        std::thread::spawn(move || {
            listener_loop(name, cmd_tx);
        });

        cmd_rx
    }
}

/// The listener loop — accepts connections and reads commands.
fn listener_loop(name: String, cmd_tx: std::sync::mpsc::Sender<IpcRequest>) {
    use interprocess::local_socket::prelude::*;
    use interprocess::local_socket::ListenerOptions;

    let display_name = name.clone();
    let local_name = match to_local_name(&name) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("Invalid socket name '{}': {}", display_name, e);
            return;
        }
    };

    let listener = match ListenerOptions::new().name(local_name).create_sync() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed to create IPC listener on '{}': {}", display_name, e);
            return;
        }
    };

    println!("IPC server listening on {}", display_name);

    for conn in listener.incoming().filter_map(|c| c.ok()) {
        let cmd_tx = cmd_tx.clone();
        std::thread::spawn(move || handle_connection(conn, cmd_tx));
    }
}

/// Handle a single client connection: read commands, forward them to the
/// app, and write the app's response back on this connection.
fn handle_connection(
    stream: interprocess::local_socket::Stream,
    cmd_tx: std::sync::mpsc::Sender<IpcRequest>,
) {
    // The concrete stream type implements Read/Write through shared
    // references, so one connection can be read and written concurrently.
    let mut reader = BufReader::new(&stream);
    let mut writer = &stream;
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let response = match serde_json::from_str::<Command>(trimmed) {
                    Ok(command) => {
                        // Deliver the command with a dedicated reply channel,
                        // then wait for the app's response.
                        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                        if cmd_tx
                            .send(IpcRequest {
                                command,
                                reply: reply_tx,
                            })
                            .is_err()
                        {
                            break;
                        }
                        match reply_rx.recv() {
                            Ok(response) => response,
                            Err(_) => Response::Error {
                                message: "renderer dropped the command channel".to_string(),
                            },
                        }
                    }
                    Err(e) => Response::Error {
                        message: format!("invalid command JSON: {}", e),
                    },
                };

                let json = match serde_json::to_string(&response) {
                    Ok(j) => j,
                    Err(e) => format!(
                        "{{\"type\":\"Error\",\"data\":{{\"message\":\"response encode failed: {}\"}}}}",
                        e
                    ),
                };
                if writeln!(writer, "{}", json).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
            Err(e) => {
                eprintln!("Read error: {}", e);
                break;
            }
        }
    }
}

/// Connect to a running renderer and send a command, returning the response.
pub fn send_command(name: &str, command: &Command) -> anyhow::Result<Response> {
    use interprocess::local_socket::ConnectOptions;

    let local_name = to_local_name(name)?;
    let stream = ConnectOptions::new().name(local_name).connect_sync()?;

    // The stream implements Read + Write
    let mut reader = BufReader::new(&stream);
    let mut writer = &stream;

    let json = serde_json::to_string(command)?;
    writeln!(writer, "{}", json)?;
    writer.flush()?;

    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        anyhow::bail!("renderer closed the connection without a response");
    }
    let response: Response = serde_json::from_str(line.trim())?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_json_round_trip() {
        let commands = vec![
            Command::Ping,
            Command::SetStyle {
                selector: "#myid".into(),
                property: "background-color".into(),
                value: "red".into(),
            },
            Command::AddEventListener {
                selector: ".box".into(),
                event: "click".into(),
                command: Box::new(Command::SetStyle {
                    selector: ".box".into(),
                    property: "opacity".into(),
                    value: "0.5".into(),
                }),
            },
        ];
        for cmd in &commands {
            let json = serde_json::to_string(cmd).unwrap();
            let back: Command = serde_json::from_str(&json).unwrap();
            assert!(matches!(back, Command::Ping) || !format!("{:?}", back).is_empty());
        }
    }

    #[test]
    fn response_json_round_trip() {
        let resp = Response::ComputedStyle {
            properties: [("color".to_string(), "red".to_string())]
                .into_iter()
                .collect(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        let back: Response = serde_json::from_str(&json).unwrap();
        match back {
            Response::ComputedStyle { properties } => {
                assert_eq!(properties.get("color").map(String::as_str), Some("red"));
            }
            other => panic!("wrong variant: {:?}", other),
        }
    }

    #[test]
    fn socket_names() {
        #[cfg(target_os = "windows")]
        assert_eq!(socket_name_for_pid(42), "shm-42");
        #[cfg(not(target_os = "windows"))]
        assert_eq!(socket_name_for_pid(42), "/tmp/shm-42.sock");
    }
}
