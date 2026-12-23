// IPC module — Unix domain socket server (Linux/macOS) / named pipe (Windows)
// for real-time communication with the renderer.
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

/// Get the platform-appropriate socket path for a given PID.
pub fn socket_path_for_pid(pid: u32) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("\\\\.\\pipe\\shm-{}", pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("/tmp/shm-{}.sock", pid)
    }
}

/// The IPC server — listens on a socket and dispatches commands.
pub struct IpcServer {
    socket_path: String,
}

impl IpcServer {
    pub fn new(pid: u32) -> Self {
        Self {
            socket_path: socket_path_for_pid(pid),
        }
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    /// Start listening for connections in a background thread.
    /// Returns a receiver for incoming commands.
    pub fn start(self) -> std::sync::mpsc::Receiver<Command> {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let socket_path = self.socket_path.clone();

        std::thread::spawn(move || {
            listener_loop(socket_path, cmd_tx);
        });

        cmd_rx
    }
}

/// The listener loop — accepts connections and reads commands.
#[cfg(unix)]
fn listener_loop(socket_path: String, cmd_tx: std::sync::mpsc::Sender<Command>) {
    use std::os::unix::net::UnixListener;

    // Remove old socket file if it exists
    let _ = std::fs::remove_file(&socket_path);

    let listener = match UnixListener::bind(&socket_path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed to bind IPC socket {}: {}", socket_path, e);
            return;
        }
    };

    println!("IPC server listening on {}", socket_path);

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let cmd_tx = cmd_tx.clone();
                std::thread::spawn(move || handle_connection(stream, cmd_tx));
            }
            Err(e) => {
                eprintln!("Accept error: {}", e);
            }
        }
    }
}

#[cfg(windows)]
fn listener_loop(socket_path: String, cmd_tx: std::sync::mpsc::Sender<Command>) {
    // Windows named pipes require a different approach.
    // For now, fall back to a TCP socket on loopback.
    eprintln!("Windows named pipe IPC not yet implemented. Use Unix socket on Linux/macOS.");
    let _ = (socket_path, cmd_tx);
}

/// Handle a single client connection.
#[cfg(unix)]
fn handle_connection(
    stream: std::os::unix::net::UnixStream,
    cmd_tx: std::sync::mpsc::Sender<Command>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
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

#[cfg(windows)]
fn handle_connection(
    _stream: std::net::TcpStream,
    _cmd_tx: std::sync::mpsc::Sender<Command>,
) {
    // Not implemented for Windows yet
}

/// Connect to a running renderer and send a command.
#[cfg(unix)]
pub fn send_command(socket_path: &str, command: &Command) -> anyhow::Result<Response> {
    use std::os::unix::net::UnixStream;

    let stream = UnixStream::connect(socket_path)?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let json = serde_json::to_string(command)?;
    writeln!(writer, "{}", json)?;
    writer.flush()?;

    let mut line = String::new();
    reader.read_line(&mut line)?;
    let response: Response = serde_json::from_str(line.trim())?;
    Ok(response)
}

#[cfg(windows)]
pub fn send_command(_socket_path: &str, _command: &Command) -> anyhow::Result<Response> {
    anyhow::bail!("Windows IPC not yet implemented")
}
