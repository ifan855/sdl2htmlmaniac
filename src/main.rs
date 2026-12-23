use anyhow::{anyhow, Result};
use sdl2htmlmaniac::css::parser::StyleSheet;
use sdl2htmlmaniac::html;
use sdl2htmlmaniac::ipc::IpcServer;
use sdl2htmlmaniac::layout::{layout_document, LayoutContext};
use sdl2htmlmaniac::render;

fn main() -> Result<()> {
    env_logger::init();

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: sdl2htmlmaniac <html-file> [css-file]");
        eprintln!("       sdl2htmlmaniac --demo");
        std::process::exit(1);
    }

    if args[1] == "--demo" {
        return run_demo();
    }

    let html_path = &args[1];
    let css_path = args.get(2);

    println!("Parsing HTML from {}...", html_path);
    let dom = html::parse_html_file(html_path)?;

    let mut stylesheets = Vec::new();
    if let Some(css) = css_path {
        println!("Parsing CSS from {}...", css);
        stylesheets.push(StyleSheet::from_file(css)?);
    }

    collect_inline_styles(&dom, &mut stylesheets);

    let sdl_context = sdl2::init().map_err(|e| anyhow!("SDL2 init failed: {}", e))?;
    let mut canvas = render::create_window(&sdl_context, "sdl2htmlmaniac", 800, 600)
        .map_err(|e| anyhow!("Window creation failed: {}", e))?;

    let pid = std::process::id();
    let ipc_server = IpcServer::new(pid);
    let socket_path = ipc_server.socket_name().to_string();
    let cmd_receiver = ipc_server.start();
    println!("IPC socket: {}", socket_path);

    let (width, height) = canvas
        .output_size()
        .map_err(|e| anyhow!("Failed to get window size: {}", e))?;
    let ctx = LayoutContext {
        viewport_width: width as f32,
        viewport_height: height as f32,
        root_font_size: 16.0,
    };

    let layout_tree = layout_document(&dom.document, &stylesheets, &ctx);

    let mut event_pump = sdl_context
        .event_pump()
        .map_err(|e| anyhow!("Failed to create event pump: {}", e))?;
    let mut running = true;

    while running {
        for event in event_pump.poll_iter() {
            if let sdl2::event::Event::Quit { .. } = event {
                running = false;
            }
        }

        while let Ok(cmd) = cmd_receiver.try_recv() {
            println!("IPC command: {:?}", cmd);
        }

        let mut renderer = render::Renderer::new(&mut canvas);
        renderer.render(&layout_tree, &ctx);

        std::thread::sleep(std::time::Duration::from_millis(16));
    }

    Ok(())
}

/// Collect styles from <style> tags and <link rel="stylesheet"> tags.
fn collect_inline_styles(dom: &html::RcDom, stylesheets: &mut Vec<StyleSheet>) {
    let style_elements = html::find_all(&dom.document, &|h| {
        html::tag_name(h).as_deref() == Some("style")
    });
    for style_el in style_elements {
        let css = html::text_content(&style_el);
        if !css.trim().is_empty() {
            stylesheets.push(StyleSheet::parse(&css));
        }
    }

    let link_elements = html::find_all(&dom.document, &|h| {
        if html::tag_name(h).as_deref() != Some("link") {
            return false;
        }
        html::get_attribute(h, "rel").as_deref() == Some("stylesheet")
    });
    for link_el in link_elements {
        if let Some(href) = html::get_attribute(&link_el, "href") {
            if let Ok(sheet) = StyleSheet::from_file(&href) {
                stylesheets.push(sheet);
            }
        }
    }
}

/// Run a demo with inline HTML/CSS.
fn run_demo() -> Result<()> {
    let demo_html = r#"<!DOCTYPE html>
<html>
<head>
<style>
    body { margin: 0; font-family: sans-serif; }
    .container { display: flex; padding: 20px; background: #1a1a2e; }
    .box {
        flex: 1;
        margin: 10px;
        padding: 20px;
        background: #16213e;
        color: white;
    }
    .box h2 { color: #e94560; margin-top: 0; }
    #grid-demo { display: grid; grid-template-columns: 1fr 1fr 1fr; gap: 10px; padding: 20px; }
    .grid-item { background: #0f3460; color: white; padding: 15px; text-align: center; }
</style>
</head>
<body>
    <div class="container">
        <div class="box"><h2>Flexbox</h2><p>Three equal boxes</p></div>
        <div class="box"><h2>Layout</h2><p>Powered by SDL2</p></div>
        <div class="box"><h2>CSS</h2><p>Variables, transitions</p></div>
    </div>
    <div id="grid-demo">
        <div class="grid-item">Grid 1</div>
        <div class="grid-item">Grid 2</div>
        <div class="grid-item">Grid 3</div>
        <div class="grid-item">Grid 4</div>
        <div class="grid-item">Grid 5</div>
        <div class="grid-item">Grid 6</div>
    </div>
</body>
</html>"#;

    println!("Running demo...");
    let dom = html::parse_html(demo_html);

    let mut stylesheets = Vec::new();
    collect_inline_styles(&dom, &mut stylesheets);

    let sdl_context = sdl2::init().map_err(|e| anyhow!("SDL2 init failed: {}", e))?;
    let mut canvas = render::create_window(&sdl_context, "sdl2htmlmaniac — Demo", 800, 600)
        .map_err(|e| anyhow!("Window creation failed: {}", e))?;

    let pid = std::process::id();
    let ipc_server = IpcServer::new(pid);
    let socket_path = ipc_server.socket_name().to_string();
    let _cmd_receiver = ipc_server.start();
    println!("IPC socket: {}", socket_path);

    let (width, height) = canvas
        .output_size()
        .map_err(|e| anyhow!("Failed to get window size: {}", e))?;
    let ctx = LayoutContext {
        viewport_width: width as f32,
        viewport_height: height as f32,
        root_font_size: 16.0,
    };

    let layout_tree = layout_document(&dom.document, &stylesheets, &ctx);

    let mut event_pump = sdl_context
        .event_pump()
        .map_err(|e| anyhow!("Failed to create event pump: {}", e))?;
    let mut running = true;

    while running {
        for event in event_pump.poll_iter() {
            if let sdl2::event::Event::Quit { .. } = event {
                running = false;
            }
        }

        let mut renderer = render::Renderer::new(&mut canvas);
        renderer.render(&layout_tree, &ctx);

        std::thread::sleep(std::time::Duration::from_millis(16));
    }

    Ok(())
}
