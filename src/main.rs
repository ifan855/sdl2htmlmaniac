use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sdl2::event::{Event, WindowEvent};
use sdl2::mouse::MouseButton;

use sdl2htmlmaniac::animation::{self, AnimationEngine};
use sdl2htmlmaniac::css::parser::{self, StyleSheet};
use sdl2htmlmaniac::css::{self, Keyframe};
use sdl2htmlmaniac::events::{describe_target, EventListener, EventSystem};
use sdl2htmlmaniac::html;
use sdl2htmlmaniac::ipc::{Command, IpcServer, Response};
use sdl2htmlmaniac::layout::{
    find_box_by_element, layout_document, LayoutBox, LayoutContext, PixelPoint,
};
use sdl2htmlmaniac::render;

fn main() -> Result<()> {
    env_logger::init();

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: sdl2htmlmaniac <html-file> [css-file]");
        eprintln!("       sdl2htmlmaniac --demo");
        eprintln!("       sdl2htmlmaniac --demo --screenshot out.bmp");
        std::process::exit(1);
    }

    // --screenshot <path>: render one frame to a file and exit (headless).
    let screenshot_path = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .cloned();

    let (html_source, base_dir) = if args[1] == "--demo" {
        println!("Running demo...");
        (demo_html().to_string(), None)
    } else {
        let html_path = &args[1];
        println!("Parsing HTML from {}...", html_path);
        let source = std::fs::read_to_string(html_path)
            .map_err(|e| anyhow!("cannot read '{}': {}", html_path, e))?;
        let base_dir = Path::new(html_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf());
        (source, base_dir)
    };

    let extra_css = args.get(2).filter(|s| !s.starts_with("--"));

    let sdl_context = sdl2::init().map_err(|e| anyhow!("SDL2 init failed: {}", e))?;
    let mut canvas = render::create_window(&sdl_context, "sdl2htmlmaniac", 800, 600)
        .map_err(|e| anyhow!("Window creation failed: {}", e))?;

    let pid = std::process::id();
    let ipc_server = IpcServer::new(pid);
    let socket_path = ipc_server.socket_name().to_string();
    let cmd_receiver = ipc_server.start();
    println!("IPC socket: {}", socket_path);
    println!("Control the window with: shm-cli {} <command>", pid);

    let mut app = App::new(html_source, extra_css.cloned(), base_dir)?;
    let (width, height) = canvas
        .output_size()
        .map_err(|e| anyhow!("Failed to get window size: {}", e))?;
    app.ctx.viewport_width = width as f32;
    app.ctx.viewport_height = height as f32;
    app.relayout();

    // Screenshot mode: render one frame to a file and exit.
    if let Some(path) = screenshot_path {
        // Apply a first animation tick so keyframed properties are visible.
        app.tick_animations();
        if app.dirty {
            app.relayout();
        }
        {
            let mut renderer = render::Renderer::new(&mut canvas);
            renderer.render(&app.layout, &app.ctx);
        }
        save_screenshot(&mut canvas, &path)?;
        println!("Screenshot saved to {}", path);
        return Ok(());
    }

    let mut event_pump = sdl_context
        .event_pump()
        .map_err(|e| anyhow!("Failed to create event pump: {}", e))?;

    // One renderer for the whole session: it owns the font manager, and
    // recreating it per frame used to reload every font ~60 times a second.
    let mut renderer = render::Renderer::new(&mut canvas);

    let mut running = true;
    while running {
        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. } => {
                    running = false;
                }
                Event::Window {
                    win_event: WindowEvent::Resized(w, h),
                    ..
                } => {
                    app.ctx.viewport_width = w as f32;
                    app.ctx.viewport_height = h as f32;
                    app.dirty = true;
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    app.handle_click(x, y);
                }
                _ => {}
            }
        }

        // Drain and apply IPC commands.
        while let Ok(req) = cmd_receiver.try_recv() {
            let response = app.handle_command(req.command);
            let _ = req.reply.send(response);
        }

        // Advance CSS animations and transitions.
        app.tick_animations();

        if app.dirty {
            app.relayout();
        }

        renderer.render(&app.layout, &app.ctx);

        std::thread::sleep(Duration::from_millis(16));
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Application state
// ---------------------------------------------------------------------------

/// A running @keyframes animation bound to a DOM element.
struct KeyframeRun {
    element: html::Handle,
    animation: animation::RunningAnimation,
}

struct App {
    dom: html::RcDom,
    /// All active stylesheets: UA defaults, document sheets, and IPC
    /// selector-level overrides (appended, so they win the cascade).
    stylesheets: Vec<StyleSheet>,
    keyframes: HashMap<String, Vec<Keyframe>>,
    ctx: LayoutContext,
    layout: LayoutBox,
    events: EventSystem,
    transitions: AnimationEngine,
    /// element ptr → animated property values (from @keyframes runs)
    anim_overrides: HashMap<usize, HashMap<String, String>>,
    /// element ptr → interpolated property values (from transitions)
    transition_overrides: HashMap<usize, HashMap<String, String>>,
    keyframe_runs: Vec<KeyframeRun>,
    started_animations: HashSet<(usize, String)>,
    dirty: bool,
}

impl App {
    fn new(
        html_source: String,
        extra_css: Option<String>,
        base_dir: Option<PathBuf>,
    ) -> Result<App> {
        let dom = html::parse_html(&html_source);

        let mut stylesheets = Vec::new();
        // Minimal UA defaults so plain HTML renders sensibly.
        stylesheets.push(StyleSheet::parse(ua_stylesheet()));
        if let Some(css_path) = extra_css {
            println!("Parsing CSS from {}...", css_path);
            stylesheets.push(StyleSheet::from_file(&css_path)?);
        }
        collect_inline_styles(&dom, &mut stylesheets, base_dir.as_deref());

        let mut keyframes = HashMap::new();
        for sheet in &stylesheets {
            for (name, frames) in &sheet.keyframes {
                keyframes.insert(name.clone(), frames.clone());
            }
        }

        let ctx = LayoutContext::default();
        let layout = layout_document(&dom.document, &stylesheets, &ctx);

        Ok(App {
            dom,
            stylesheets,
            keyframes,
            ctx,
            layout,
            events: EventSystem::new(),
            transitions: AnimationEngine::new(),
            anim_overrides: HashMap::new(),
            transition_overrides: HashMap::new(),
            keyframe_runs: Vec::new(),
            started_animations: HashSet::new(),
            dirty: false,
        })
    }

    /// Recompute the layout tree from the DOM and stylesheets.
    fn relayout(&mut self) {
        self.layout = layout_document(&self.dom.document, &self.stylesheets, &self.ctx);
        self.start_animations();
        self.dirty = false;
    }

    /// Find elements with `animation:` declarations that have @keyframes
    /// definitions, and start the ones that are not running yet.
    fn start_animations(&mut self) {
        let mut to_start: Vec<(html::Handle, &css::Animation)> = Vec::new();
        collect_animation_elements(&self.layout, &self.keyframes, &mut to_start);

        for (element, animation) in to_start {
            let ptr = Rc::as_ptr(&element) as usize;
            let key = (ptr, animation.name.clone());
            if self.started_animations.contains(&key) {
                continue;
            }
            let Some(frames_src) = self.keyframes.get(&animation.name) else {
                continue;
            };

            let mut frames: Vec<(f32, HashMap<String, String>)> = Vec::new();
            for kf in frames_src {
                let progress = parser::keyframe_progress(&kf.selector);
                let mut props = HashMap::new();
                for decl in &kf.declarations {
                    props.insert(
                        decl.property.clone(),
                        css::declaration_to_string(&decl.value),
                    );
                }
                frames.push((progress, props));
            }
            if frames.is_empty() {
                continue;
            }

            let run = animation::start_animation(
                Duration::from_millis(animation.duration.to_ms().max(0.0) as u64),
                Duration::from_millis(animation.delay.to_ms().max(0.0) as u64),
                animation.iteration_count,
                animation.direction,
                animation.fill_mode,
                animation.timing_function.clone(),
                frames,
            );
            self.keyframe_runs.push(KeyframeRun {
                element: element.clone(),
                animation: run,
            });
            self.started_animations.insert(key);
        }
    }

    /// Advance running @keyframes animations and transitions, and rebuild
    /// the per-element style overrides consumed by `compute_style`.
    fn tick_animations(&mut self) {
        let now = Instant::now();
        let mut changed = false;

        // ---- @keyframes animations ----
        let mut anim_map: HashMap<usize, HashMap<String, String>> = HashMap::new();
        for run in &self.keyframe_runs {
            if let Some(props) = animation::sample_animation(&run.animation, now) {
                if props.is_empty() {
                    continue;
                }
                let ptr = Rc::as_ptr(&run.element) as usize;
                anim_map.entry(ptr).or_default().extend(props);
            }
        }
        if anim_map != self.anim_overrides {
            self.anim_overrides = anim_map;
            changed = true;
        }

        // ---- transitions ----
        let updates = self.transitions.update();
        if !updates.is_empty() {
            changed = true;
        }
        for (key, value) in updates {
            if let Some((ptr, prop)) = split_transition_key(&key) {
                self.transition_overrides
                    .entry(ptr)
                    .or_default()
                    .insert(prop, value);
            }
        }
        // Drop overrides for transitions that finished; the IPC override
        // stylesheet already carries their end value.
        let ended: Vec<(usize, String)> = self
            .transition_overrides
            .iter()
            .flat_map(|(ptr, props)| props.keys().map(move |p| (*ptr, p.clone())))
            .filter(|(ptr, prop)| {
                !self
                    .transitions
                    .has_transition(&format!("{}:{}", ptr, prop))
            })
            .collect();
        for (ptr, prop) in ended {
            changed = true;
            if let Some(props) = self.transition_overrides.get_mut(&ptr) {
                props.remove(&prop);
                if props.is_empty() {
                    self.transition_overrides.remove(&ptr);
                }
            }
        }

        if changed {
            let mut combined: HashMap<usize, Vec<(String, String)>> = HashMap::new();
            for (ptr, props) in &self.anim_overrides {
                combined.insert(
                    *ptr,
                    props.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                );
            }
            for (ptr, props) in &self.transition_overrides {
                let entry = combined.entry(*ptr).or_default();
                for (k, v) in props {
                    if let Some(existing) = entry.iter_mut().find(|(ek, _)| ek == k) {
                        existing.1 = v.clone();
                    } else {
                        entry.push((k.clone(), v.clone()));
                    }
                }
            }
            self.ctx.style_overrides = combined;
            self.dirty = true;
        }
    }

    /// Handle a mouse click: hit-test the layout, dispatch registered
    /// listeners, and run their commands.
    fn handle_click(&mut self, x: i32, y: i32) {
        let Some(target) = pick_box(&self.layout, x as f32, y as f32) else {
            return;
        };
        let element = target.element.clone();
        let target_desc = describe_target(&element);
        let commands = self.events.dispatch("click", &element);
        if commands.is_empty() {
            return;
        }
        println!("Event: click on {}", target_desc);
        for command in commands {
            let response = self.handle_command(command);
            println!("  → {:?}", response);
        }
    }

    /// Apply an IPC command to the live document.
    fn handle_command(&mut self, command: Command) -> Response {
        match command {
            Command::Ping => Response::Pong,

            Command::SetStyle {
                selector,
                property,
                value,
            } => {
                let sheet_text = format!("{} {{ {}: {}; }}", selector, property, value);
                let sheet = StyleSheet::parse(&sheet_text);
                if sheet.rules.is_empty() {
                    return Response::Error {
                        message: format!("invalid selector or declaration: {}", sheet_text),
                    };
                }
                // Capture current values and start transitions where the
                // element defines one for this property.
                self.start_transitions_for(&selector, &property, &value);
                self.stylesheets.push(sheet);
                self.dirty = true;
                Response::Ok
            }

            Command::SetAttribute {
                selector,
                name,
                value,
            } => {
                let Some(element) = css::find_first_match(&self.dom.document, &selector) else {
                    return Response::Error {
                        message: format!("no element matches '{}'", selector),
                    };
                };
                set_dom_attribute(&element, &name, &value);
                self.dirty = true;
                Response::Ok
            }

            Command::GetComputedStyle { selector } => {
                let Some(element) = css::find_first_match(&self.dom.document, &selector) else {
                    return Response::Error {
                        message: format!("no element matches '{}'", selector),
                    };
                };
                let Some(box_ref) = find_box_by_element(&self.layout, &element) else {
                    return Response::Error {
                        message: "element is not laid out".to_string(),
                    };
                };
                Response::ComputedStyle {
                    properties: css::computed_style_to_map(&box_ref.style),
                }
            }

            Command::GetBoundingRect { selector } => {
                let Some(element) = css::find_first_match(&self.dom.document, &selector) else {
                    return Response::Error {
                        message: format!("no element matches '{}'", selector),
                    };
                };
                let Some(box_ref) = find_box_by_element(&self.layout, &element) else {
                    return Response::Error {
                        message: "element is not laid out".to_string(),
                    };
                };
                Response::BoundingRect {
                    x: box_ref.rect.origin.x,
                    y: box_ref.rect.origin.y,
                    width: box_ref.rect.width(),
                    height: box_ref.rect.height(),
                }
            }

            Command::Navigate { url } => {
                let path = url
                    .strip_prefix("file://")
                    .map(str::to_string)
                    .unwrap_or(url);
                match std::fs::read_to_string(&path) {
                    Ok(source) => {
                        let base_dir =
                            Path::new(&path).parent().map(|p| p.to_path_buf());
                        match App::new(source, None, base_dir) {
                            Ok(mut new_app) => {
                                new_app.ctx.viewport_width = self.ctx.viewport_width;
                                new_app.ctx.viewport_height = self.ctx.viewport_height;
                                *self = new_app;
                                self.relayout();
                                Response::Ok
                            }
                            Err(e) => Response::Error {
                                message: format!("failed to render '{}': {}", path, e),
                            },
                        }
                    }
                    Err(e) => Response::Error {
                        message: format!("cannot read '{}': {}", path, e),
                    },
                }
            }

            Command::AddEventListener {
                selector,
                event,
                command,
            } => {
                self.events.add_listener(EventListener {
                    selector,
                    event,
                    command: *command,
                });
                Response::Ok
            }

            Command::RemoveEventListener { selector, event } => {
                self.events.remove_listeners(&selector, &event);
                Response::Ok
            }
        }
    }

    /// For every element matching `selector` that has a transition covering
    /// `property`, start an animation from the current value to `new_value`.
    fn start_transitions_for(&mut self, selector: &str, property: &str, new_value: &str) {
        let matches = css::find_all_matches(&self.dom.document, selector);
        for element in matches {
            let Some(box_ref) = find_box_by_element(&self.layout, &element) else {
                continue;
            };
            let Some(transition) = box_ref
                .style
                .transitions
                .iter()
                .find(|t| t.property == property || t.property == "all")
                .cloned()
            else {
                continue;
            };
            let Some(old_value) = css::style_property_value(&box_ref.style, property) else {
                continue;
            };
            if old_value == new_value {
                continue;
            }
            let ptr = Rc::as_ptr(&element) as usize;
            self.transitions.start_transition(
                &ptr.to_string(),
                &transition,
                old_value,
                new_value.to_string(),
            );
        }
    }
}

/// Split a transition key "element_ptr:property" back into its parts.
fn split_transition_key(key: &str) -> Option<(usize, String)> {
    let (ptr_str, prop) = key.rsplit_once(':')?;
    let ptr = ptr_str.parse::<usize>().ok()?;
    Some((ptr, prop.to_string()))
}

/// Walk the layout tree collecting elements with animations that have
/// matching @keyframes definitions.
fn collect_animation_elements<'a>(
    box_ref: &'a LayoutBox,
    keyframes: &HashMap<String, Vec<Keyframe>>,
    out: &mut Vec<(html::Handle, &'a css::Animation)>,
) {
    for animation in &box_ref.style.animations {
        if keyframes.contains_key(&animation.name) {
            out.push((box_ref.element.clone(), animation));
        }
    }
    for child in &box_ref.children {
        collect_animation_elements(child, keyframes, out);
    }
}

/// Hit-test: find the deepest box containing the point. Later siblings are
/// checked first because they paint on top.
fn pick_box(root: &LayoutBox, x: f32, y: f32) -> Option<&LayoutBox> {
    if !root.rect.contains(PixelPoint::new(x, y)) {
        return None;
    }
    for child in root.children.iter().rev() {
        if let Some(found) = pick_box(child, x, y) {
            return Some(found);
        }
    }
    Some(root)
}

/// Collect styles from <style> tags and <link rel="stylesheet"> tags.
/// Link hrefs resolve relative to the HTML file's directory when known.
fn collect_inline_styles(
    dom: &html::RcDom,
    stylesheets: &mut Vec<StyleSheet>,
    base_dir: Option<&Path>,
) {
    let style_elements = html::find_all(&dom.document, &|h| {
        html::tag_name(h).as_deref() == Some("style")
    });
    for style_el in style_elements {
        let css_text = html::text_content(&style_el);
        if !css_text.trim().is_empty() {
            stylesheets.push(StyleSheet::parse(&css_text));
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
            let path = match base_dir {
                Some(dir) => dir.join(&href),
                None => PathBuf::from(&href),
            };
            match StyleSheet::from_file(&path.to_string_lossy()) {
                Ok(sheet) => stylesheets.push(sheet),
                Err(e) => eprintln!("Warning: cannot load stylesheet '{}': {}", href, e),
            }
        }
    }
}

/// Read the canvas framebuffer and save it as a BMP image.
fn save_screenshot(canvas: &mut sdl2::render::Canvas<sdl2::video::Window>, path: &str) -> Result<()> {
    use sdl2::pixels::PixelFormatEnum;
    use sdl2::rect::Rect as SdlRect;
    use sdl2::surface::Surface;

    let (width, height) = canvas
        .output_size()
        .map_err(|e| anyhow!("cannot query window size: {}", e))?;
    let pixels = canvas
        .read_pixels(
            SdlRect::new(0, 0, width, height),
            PixelFormatEnum::ABGR8888,
        )
        .map_err(|e| anyhow!("cannot read framebuffer: {}", e))?;

    let mut surface = Surface::new(width, height, PixelFormatEnum::ABGR8888)
        .map_err(|e| anyhow!("cannot create surface: {}", e))?;
    surface.with_lock_mut(|buffer| {
        buffer.copy_from_slice(&pixels);
    });
    surface
        .save_bmp(path)
        .map_err(|e| anyhow!("cannot save screenshot: {}", e))?;
    Ok(())
}

/// Set (or replace) an HTML attribute on a DOM element.
fn set_dom_attribute(element: &html::Handle, name: &str, value: &str) {
    use markup5ever::{Attribute, LocalName, Namespace, QualName};
    use markup5ever_rcdom::NodeData;

    if let NodeData::Element { attrs, .. } = &element.data {
        let local: LocalName = name.to_lowercase().as_str().into();
        // One borrow for both branches: an if-let scrutinee keeps its
        // temporary borrow alive through the else, so borrowing again
        // there would panic at runtime.
        let mut borrowed = attrs.borrow_mut();
        if let Some(existing) = borrowed.iter_mut().find(|a| a.name.local == local) {
            existing.value = value.into();
        } else {
            borrowed.push(Attribute {
                name: QualName {
                    prefix: None,
                    // Attributes without a prefix live in the empty
                    // namespace, exactly like the HTML parser produces.
                    ns: Namespace::from(""),
                    local,
                },
                value: value.into(),
            });
        }
    }
}

/// Minimal user-agent defaults: headings, paragraphs, and emphasis.
fn ua_stylesheet() -> &'static str {
    "
    h1 { font-size: 2em; font-weight: bold; margin: 0.67em 0; }
    h2 { font-size: 1.5em; font-weight: bold; margin: 0.75em 0; }
    h3 { font-size: 1.17em; font-weight: bold; margin: 0.83em 0; }
    h4 { font-size: 1em; font-weight: bold; margin: 1em 0; }
    h5 { font-size: 0.83em; font-weight: bold; margin: 1.33em 0; }
    h6 { font-size: 0.67em; font-weight: bold; margin: 1.67em 0; }
    p { margin: 1em 0; }
    b, strong { font-weight: bold; }
    i, em { font-style: italic; }
    ul, ol { margin: 1em 0; padding-left: 40px; }
    body { margin: 8px; }
    "
}

/// Built-in demo document: flexbox, CSS Grid with implicit rows, and a
/// running @keyframes animation.
fn demo_html() -> &'static str {
    r#"<!DOCTYPE html>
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
        transition: background-color 0.5s ease;
    }
    .box h2 { color: #e94560; margin-top: 0; }
    #grid-demo { display: grid; grid-template-columns: 1fr 1fr 1fr; gap: 10px; padding: 20px; }
    .grid-item { background: #0f3460; color: white; padding: 15px; text-align: center; }
    @keyframes pulse {
        from { background-color: #0f3460; }
        to { background-color: #e94560; }
    }
    #animate-demo { display: flex; gap: 10px; padding: 20px; }
    .pulse {
        flex: 1;
        padding: 20px;
        color: white;
        text-align: center;
        animation: pulse 1.5s ease-in-out infinite alternate;
    }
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
    <div id="animate-demo">
        <div class="pulse">CSS animations</div>
    </div>
</body>
</html>"#
}
