use anyhow::Result;
use sdl2htmlmaniac::ipc::{send_command, socket_path_for_pid, Command, Response};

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
        eprintln!("  set-style <selector> <prop> <value>     Set a CSS property");
        eprintln!("  set-attr <selector> <name> <value>      Set an HTML attribute");
        eprintln!("  get-style <selector>                    Get computed style");
        eprintln!("  get-rect <selector>                     Get bounding rect");
        eprintln!("  listen <selector> <event> <cmd> [args]  Register event listener");
        eprintln!();
        eprintln!("Examples:");
        eprintln!("  shm-cli 1234 ping");
        eprintln!("  shm-cli 1234 set-style '#myid' background-color red");
        eprintln!("  shm-cli 1234 set-style '.box' opacity 0.5");
        std::process::exit(1);
    }

    let pid: u32 = args[1].parse()?;
    let socket_path = socket_path_for_pid(pid);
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
        _ => {
            eprintln!("Unknown command: {}", subcommand);
            std::process::exit(1);
        }
    };

    match send_command(&socket_path, &command) {
        Ok(Response::Ok) => println!("OK"),
        Ok(Response::Pong) => println!("Pong! Renderer is alive (pid={})", pid),
        Ok(Response::Error { message }) => eprintln!("Error: {}", message),
        Ok(Response::ComputedStyle { properties }) => {
            for (k, v) in properties {
                println!("  {} = {}", k, v);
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
