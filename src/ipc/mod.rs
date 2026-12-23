// IPC module — cross-platform local socket server.
// Linux/macOS: Unix domain socket at /tmp/shm-<pid>.sock
// Windows: Named pipe
//
// Protocol: JSON messages, newline-delimited.

use std::io::{BufRead, BufReader, Write};

use serde::{Deserialize, Serialize};

/// A message sent from the CLI to the renderer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum Command {
    /// Set a CSS property on an element
    SetStyle {
        selector: String,
        property: String,
        value: String,
    },
    /// Set an HTML attribute on an element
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
    /// Remove an event listener
    RemoveEventListener { selector: String, event: String },
    /// Get the computed style of an element
    GetComputedStyle { selector: String },
    /// Get the bounding rect of an element
    GetBoundingRect { selector: String },
    /// Navigate to a new HTML document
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
    /// Returns a receiver for incoming commands.
    pub fn start(self) -> std::sync::mpsc::Receiver<Command> {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let name = self.name.clone();

        std::thread::spawn(move || {
            listener_loop(name, cmd_tx);
        });

        cmd_rx
    }
}

/// The listener loop — accepts connections and reads commands.
fn listener_loop(name: String, cmd_tx: std::sync::mpsc::Sender<Command>) {
    use interprocess::local_socket::prelude::*;
    use interprocess::local_socket::{GenericNamespaced, ListenerOptions};

    let display_name = name.clone();
    let ns_name = match name.to_ns_name::<GenericNamespaced>() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("Invalid socket name '{}': {}", display_name, e);
            return;
        }
    };

    let listener = match ListenerOptions::new().name(ns_name).create_sync() {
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

/// Handle a single client connection.
fn handle_connection<S>(stream: S, cmd_tx: std::sync::mpsc::Sender<Command>)
where
    S: interprocess::local_socket::traits::Stream + Send + 'static,
{
    let mut reader = BufReader::new(stream);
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
                match serde_json::from_str::<Command>(trimmed) {
                    Ok(cmd) => {
                        if cmd_tx.send(cmd).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("Invalid command JSON: {}", e);
                    }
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
    use interprocess::local_socket::prelude::*;
    use interprocess::local_socket::{ConnectOptions, GenericNamespaced};

    let ns_name = name.to_ns_name::<GenericNamespaced>()?;
    let stream = ConnectOptions::new().name(ns_name).connect_sync()?;

    // &Stream implements Read + Write
    let mut reader = BufReader::new(&stream);
    let mut writer = &stream;

    let json = serde_json::to_string(command)?;
    writeln!(writer, "{}", json)?;
    writer.flush()?;

    let mut line = String::new();
    reader.read_line(&mut line)?;
    let response: Response = serde_json::from_str(line.trim())?;
    Ok(response)
}
