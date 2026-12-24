use anyhow::Result;
use sdl2htmlmaniac::ipc::{send_command, socket_name_for_pid, Command, Response};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    if args.len() < 2 {
        eprintln!("shm-cli — IPC utility for sdl2htmlmaniac");
        eprintln!();
        eprintln!("Usage:");
        eprintln!("  shm-cli <pid> <command> [args...]");
        eprintln!();
        eprintln!("Commands:");
        eprintln!("  ping                                    Check if renderer is alive");
        eprintln!("  set-style <selector> <prop> <value>     Set a CSS property (live)");
        eprintln!("  set-attr <selector> <name> <value>      Set an HTML attribute");
        eprintln!("  get-style <selector>                    Get computed style");
        eprintln!("  get-rect <selector>                     Get bounding rect");
        eprintln!("  navigate <file.html>                    Load another HTML file");
        eprintln!("  listen <selector> <event> <cmd> [args]  Run <cmd> when <event> fires");
        eprintln!("  remove-listener <selector> <event>      Remove event listeners");
        eprintln!();
        eprintln!("Examples:");
        eprintln!("  shm-cli 1234 ping");
        eprintln!("  shm-cli 1234 set-style '#myid' background-color red");
        eprintln!("  shm-cli 1234 set-style '.box' opacity 0.5");
        eprintln!("  shm-cli 1234 listen '.box' click set-style '.box' background-color gold");
        std::process::exit(1);
    }

    let pid: u32 = args[1].parse()?;
    let socket_path = socket_name_for_pid(pid);
    let subcommand = args.get(2).map(|s| s.as_str()).unwrap_or("");

    let command = match subcommand {
        "ping" => Command::Ping,
        "set-style" => {
            if args.len() < 6 {
                eprintln!("Usage: shm-cli <pid> set-style <selector> <property> <value>");
                std::process::exit(1);
            }
            Command::SetStyle {
                selector: args[3].clone(),
                property: args[4].clone(),
                value: args[5..].join(" "),
            }
        }
        "set-attr" => {
            if args.len() < 6 {
                eprintln!("Usage: shm-cli <pid> set-attr <selector> <name> <value>");
                std::process::exit(1);
            }
            Command::SetAttribute {
                selector: args[3].clone(),
                name: args[4].clone(),
                value: args[5..].join(" "),
            }
        }
        "get-style" => {
            if args.len() < 4 {
                eprintln!("Usage: shm-cli <pid> get-style <selector>");
                std::process::exit(1);
            }
            Command::GetComputedStyle {
                selector: args[3].clone(),
            }
        }
        "get-rect" => {
            if args.len() < 4 {
                eprintln!("Usage: shm-cli <pid> get-rect <selector>");
                std::process::exit(1);
            }
            Command::GetBoundingRect {
                selector: args[3].clone(),
            }
        }
        "navigate" => {
            if args.len() < 4 {
                eprintln!("Usage: shm-cli <pid> navigate <file.html>");
                std::process::exit(1);
            }
            Command::Navigate {
                url: args[3].clone(),
            }
        }
        "listen" => {
            // listen <selector> <event> <cmd> [args...]
            if args.len() < 6 {
                eprintln!("Usage: shm-cli <pid> listen <selector> <event> <command> [args...]");
                eprintln!("Example: shm-cli 1234 listen '.box' click set-style '.box' background-color gold");
                std::process::exit(1);
            }
            let inner = build_command(&args[5..])?;
            Command::AddEventListener {
                selector: args[3].clone(),
                event: args[4].clone(),
                command: Box::new(inner),
            }
        }
        "remove-listener" => {
            if args.len() < 5 {
                eprintln!("Usage: shm-cli <pid> remove-listener <selector> <event>");
                std::process::exit(1);
            }
            Command::RemoveEventListener {
                selector: args[3].clone(),
                event: args[4].clone(),
            }
        }
        _ => {
            eprintln!("Unknown command: {}", subcommand);
            std::process::exit(1);
        }
    };

    match send_command(&socket_path, &command) {
        Ok(Response::Ok) => println!("OK"),
        Ok(Response::Pong) => println!("Pong! Renderer is alive (pid={})", pid),
        Ok(Response::Error { message }) => {
            eprintln!("Error: {}", message);
            std::process::exit(1);
        }
        Ok(Response::ComputedStyle { properties }) => {
            let mut keys: Vec<&String> = properties.keys().collect();
            keys.sort();
            for k in keys {
                println!("  {} = {}", k, properties[k]);
            }
        }
        Ok(Response::BoundingRect {
            x,
            y,
            width,
            height,
        }) => {
            println!("Rect: x={}, y={}, width={}, height={}", x, y, width, height);
        }
        Ok(other) => println!("Response: {:?}", other),
        Err(e) => {
            eprintln!("Failed to communicate with renderer: {}", e);
            eprintln!("Make sure the renderer is running (pid={})", pid);
            std::process::exit(1);
        }
    }

    Ok(())
}

/// Build an inner command from CLI arguments (used by `listen`).
fn build_command(args: &[String]) -> Result<Command> {
    let name = args
        .first()
        .map(|s| s.as_str())
        .ok_or_else(|| anyhow::anyhow!("listen needs a command to run"))?;

    let command = match name {
        "ping" => Command::Ping,
        "set-style" => {
            if args.len() < 4 {
                anyhow::bail!("set-style needs <selector> <property> <value>");
            }
            Command::SetStyle {
                selector: args[1].clone(),
                property: args[2].clone(),
                value: args[3..].join(" "),
            }
        }
        "set-attr" => {
            if args.len() < 4 {
                anyhow::bail!("set-attr needs <selector> <name> <value>");
            }
            Command::SetAttribute {
                selector: args[1].clone(),
                name: args[2].clone(),
                value: args[3..].join(" "),
            }
        }
        "get-style" => {
            if args.len() < 2 {
                anyhow::bail!("get-style needs <selector>");
            }
            Command::GetComputedStyle {
                selector: args[1].clone(),
            }
        }
        "get-rect" => {
            if args.len() < 2 {
                anyhow::bail!("get-rect needs <selector>");
            }
            Command::GetBoundingRect {
                selector: args[1].clone(),
            }
        }
        "navigate" => {
            if args.len() < 2 {
                anyhow::bail!("navigate needs <file>");
            }
            Command::Navigate {
                url: args[1].clone(),
            }
        }
        "listen" => {
            if args.len() < 4 {
                anyhow::bail!("nested listen needs <selector> <event> <command>");
            }
            let inner = build_command(&args[3..])?;
            Command::AddEventListener {
                selector: args[1].clone(),
                event: args[2].clone(),
                command: Box::new(inner),
            }
        }
        other => anyhow::bail!("unknown command for listener: {}", other),
    };
    Ok(command)
}
