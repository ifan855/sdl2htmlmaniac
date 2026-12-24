use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Keycode, Mod};
use sdl2::mouse::{Cursor, MouseButton, MouseWheelDirection, SystemCursor};

use sdl2htmlmaniac::animation::{self, AnimationEngine};
use sdl2htmlmaniac::assets::AssetStore;
use sdl2htmlmaniac::css::parser::{self, StyleSheet};
use sdl2htmlmaniac::css::{self, Keyframe, Overflow};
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

    // Without this SDL never emits `TextInput`, so typed characters would be
    // lost in in-page text fields.
    if let Ok(video) = sdl_context.video() {
        video.text_input().start();
    }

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
            app.register_web_fonts(&mut renderer);
            renderer.render(&app.layout, &app.ctx, app.scroll_y);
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

    let mut applied_cursor = String::from("default");
    // SDL keeps a pointer to the active cursor, so it must stay alive.
    let mut active_cursor: Option<Cursor> = None;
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
                Event::Window {
                    win_event: WindowEvent::Leave,
                    ..
                } => {
                    // Pointer left the window: nothing is hovered any more.
                    app.clear_hover();
                }
                Event::MouseButtonDown { mouse_btn, x, y, .. } => {
                    app.handle_mouse_down(mouse_btn, x, y);
                }
                Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                    app.handle_mouse_up(mouse_btn, x, y);
                }
                Event::MouseMotion { x, y, .. } => {
                    app.handle_mouse_move(x, y);
                }
                Event::KeyDown {
                    keycode,
                    keymod,
                    repeat,
                    ..
                } => {
                    let shift = keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
                    app.handle_key_down(keycode, shift, repeat);
                }
                Event::TextInput { text, .. } => {
                    app.handle_text_input(&text);
                }
                Event::MouseWheel {
                    x,
                    y,
                    direction,
                    mouse_x,
                    mouse_y,
                    ..
                } => {
                    let (dx, dy) = match direction {
                        MouseWheelDirection::Normal => (x as f32 * 40.0, -y as f32 * 40.0),
                        MouseWheelDirection::Flipped => (-x as f32 * 40.0, y as f32 * 40.0),
                        _ => (x as f32 * 40.0, -y as f32 * 40.0),
                    };
                    app.handle_wheel(dx, dy, mouse_x, mouse_y);
                }
                _ => {}
            }
        }

        // Drain and apply IPC commands.
        while let Ok(req) = cmd_receiver.try_recv() {
            let response = app.handle_command(req.command);
            let _ = req.reply.send(response);
        }

        // Reflect the CSS `cursor` of the element under the pointer.
        if app.cursor_name != applied_cursor {
            applied_cursor = app.cursor_name.clone();
            if let Ok(cursor) = Cursor::from_system(system_cursor(&applied_cursor)) {
                cursor.set();
                active_cursor = Some(cursor);
            }
        }

        // Advance CSS animations and transitions.
        app.tick_animations();

        if app.dirty {
            app.relayout();
        }
        app.register_web_fonts(&mut renderer);

        renderer.render(&app.layout, &app.ctx, app.scroll_y);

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
    /// element ptr → hover pseudo-class overrides (:hover rules)
    hover_overrides: HashMap<usize, HashMap<String, String>>,
    /// element ptr → active pseudo-class overrides (:active rules)
    active_overrides: HashMap<usize, HashMap<String, String>>,
    /// element ptr → focus pseudo-class overrides (:focus rules)
    focus_overrides: HashMap<usize, HashMap<String, String>>,
    /// element currently under the pointer
    hovered_element: Option<html::Handle>,
    /// element ptr → handle for every element that currently has hover
    /// overrides (used to start reverse transitions).
    hover_elements: HashMap<usize, html::Handle>,
    /// `:hover` chain: the pointer's element plus all of its ancestors.
    /// CSS applies `:hover` to every element in this chain, so a card stays
    /// hovered while the pointer is over one of its children.
    hover_chain: Vec<html::Handle>,
    /// element currently pressed
    active_element: Option<html::Handle>,
    /// element currently focused (clicked)
    focused_element: Option<html::Handle>,
    /// vertical scroll offset in pixels (applied to root layout position)
    scroll_y: f32,
    /// maximum scroll based on content height
    max_scroll_y: f32,
    keyframe_runs: Vec<KeyframeRun>,
    started_animations: HashSet<(usize, String)>,
    mouse_down: bool,
    drag_active: bool,
    drag_start: (f32, f32),
    last_click_at: Option<Instant>,
    last_click_target: Option<usize>,
    dirty: bool,
    /// Directory of the loaded document, used to resolve relative links.
    base_dir: Option<PathBuf>,
    /// Web fonts (@font-face) that still need handing to the renderer.
    fonts_dirty: bool,
    /// CSS `cursor` under the pointer, applied to the OS cursor.
    cursor_name: String,
    /// Last known pointer position (used to refresh `:hover` after a scroll
    /// or relayout moves the page under a stationary pointer).
    last_pointer: Option<(i32, i32)>,
    /// Guard against hover -> relayout -> hover feedback loops.
    in_hover_refresh: bool,
}

impl App {
    fn new(
        html_source: String,
        extra_css: Option<String>,
        base_dir: Option<PathBuf>,
    ) -> Result<App> {
        let dom = html::parse_html(&html_source);

        let mut stylesheets = Vec::new();
        // The layout engine prepends its built-in UA stylesheet at the lowest
        // cascade priority, so author sheets always win.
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

        let mut ctx = LayoutContext::default();
        ctx.assets = Rc::new(RefCell::new(AssetStore::new(base_dir.clone())));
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
            hover_overrides: HashMap::new(),
            active_overrides: HashMap::new(),
            focus_overrides: HashMap::new(),
            hovered_element: None,
            hover_chain: Vec::new(),
            hover_elements: HashMap::new(),
            active_element: None,
            focused_element: None,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            keyframe_runs: Vec::new(),
            started_animations: HashSet::new(),
            mouse_down: false,
            drag_active: false,
            drag_start: (0.0, 0.0),
            last_click_at: None,
            last_click_target: None,
            base_dir,
            fonts_dirty: true,
            cursor_name: "default".to_string(),
            last_pointer: None,
            in_hover_refresh: false,
            dirty: false,
        })
    }

    /// Load `@font-face` sources so the renderer can use them.
    fn register_web_fonts(&mut self, renderer: &mut render::Renderer) {
        if !self.fonts_dirty {
            return;
        }
        self.fonts_dirty = false;
        for sheet in &self.stylesheets {
            for face in &sheet.font_faces {
                let Some(url) = sdl2htmlmaniac::assets::extract_urls(&face.src).into_iter().next() else {
                    continue;
                };
                if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("//") {
                    continue; // Remote fonts are out of scope.
                }
                let path = match &self.base_dir {
                    Some(dir) => dir.join(&url),
                    None => PathBuf::from(&url),
                };
                if let Ok(data) = std::fs::read(&path) {
                    renderer.register_font_face(&face.family, data);
                }
            }
        }
    }

    /// Recompute the layout tree from the DOM and stylesheets.
    fn relayout(&mut self) {
        self.layout = layout_document(&self.dom.document, &self.stylesheets, &self.ctx);
        // Compute scroll bounds from content.
        let content_bottom = self.layout.rect.max_y();
        // Also consider children extents (body may be taller than root box)
        let max_child_bottom = max_bottom(&self.layout);
        let content_h = content_bottom.max(max_child_bottom);
        self.max_scroll_y = (content_h - self.ctx.viewport_height).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        self.start_animations();
        self.dirty = false;
        // A relayout can move elements under a stationary pointer.
        self.refresh_hover();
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
            self.rebuild_style_overrides();
            self.dirty = true;
        }
    }

    /// Scroll by delta pixels, clamped to content bounds.
    fn scroll_by(&mut self, delta: f32) {
        let next = (self.scroll_y + delta).clamp(0.0, self.max_scroll_y);
        if (next - self.scroll_y).abs() > 0.5 {
            self.scroll_y = next;
        }
    }

    fn handle_wheel(&mut self, dx: f32, dy: f32, mouse_x: i32, mouse_y: i32) {
        // Scroll the innermost scrollable container under the pointer, else the
        // document itself.
        if !self.scroll_inner_at(mouse_x, mouse_y, dy) {
            self.scroll_by(dy);
        }
        // Dispatch wheel event on hovered/pointed element if any.
        if let Some(ref el) = self.hovered_element.clone() {
            self.dispatch_event("wheel", el);
        } else {
            // best-effort: no element known
        }
        // The page moved under the pointer, so the hover target changed too.
        self.refresh_hover_at(mouse_x, mouse_y);
        self.dirty = true;
        let _ = dx;
    }

    /// Scroll the nearest `overflow: auto|scroll` container under the pointer.
    /// Returns false when the document itself should scroll instead.
    fn scroll_inner_at(&mut self, x: i32, y: i32, dy: f32) -> bool {
        let content_y = y as f32 + self.scroll_y;
        let Some((key, overflow, current)) =
            find_scroll_container(&self.layout, x as f32, content_y, &self.ctx)
        else {
            return false;
        };
        let next = (current - dy).clamp(0.0, overflow);
        if (next - current).abs() <= 0.5 {
            return true;
        }
        self.ctx.inner_scroll.borrow_mut().insert(key, next);
        self.dirty = true;
        true
    }

    fn target_at(&self, x: i32, y: i32) -> Option<html::Handle> {
        let content_y = y as f32 + self.scroll_y;
        pick_box(&self.layout, x as f32, content_y).map(|b| b.element.clone())
    }

    /// Scroll so the element with the given `id` (or `<a name>`) is visible.
    fn scroll_to_fragment(&mut self, fragment: &str) {
        let wanted = fragment.trim().to_string();
        if wanted.is_empty() {
            return;
        }
        let target = html::find_all(&self.dom.document, &|h: &html::Handle| {
            html::get_id(h).as_deref() == Some(wanted.as_str())
                || (html::tag_name(h).as_deref() == Some("a")
                    && html::get_attribute(h, "name").as_deref() == Some(wanted.as_str()))
        })
        .into_iter()
        .next();
        if let Some(target) = target {
            if let Some(layout_box) = find_box_by_element(&self.layout, &target) {
                self.scroll_y = layout_box.rect.origin.y.clamp(0.0, self.max_scroll_y.max(0.0));
                self.dirty = true;
            }
        }
    }

    fn dispatch_event(&mut self, event: &str, element: &html::Handle) {
        let commands = self.events.dispatch(event, element);
        if commands.is_empty() {
            return;
        }
        let target_desc = describe_target(element);
        println!("Event: {} on {}", event, target_desc);
        for command in commands {
            let response = self.handle_command(command);
            println!("  → {:?}", response);
        }
    }

    fn set_pseudo_overrides(&mut self, element: &html::Handle, pseudo: &str, enabled: bool) {
        let ptr = Rc::as_ptr(element) as usize;
        if enabled {
            let props = self.pseudo_declarations_for(element, pseudo);
            if props.is_empty() {
                match pseudo {
                    "hover" => { self.hover_overrides.remove(&ptr); }
                    "active" => { self.active_overrides.remove(&ptr); }
                    "focus" => { self.focus_overrides.remove(&ptr); }
                    _ => return,
                }
            } else {
                // Start transitions from current computed values where applicable.
                let mut transitions_to_start: Vec<(String, String, String)> = Vec::new();
                if let Some(lbox) = find_box_by_element(&self.layout, element) {
                    for (prop, new_val) in &props {
                        if let Some(old_val) = css::style_property_value(&lbox.style, prop) {
                            if &old_val != new_val && lbox.style.transitions.iter().any(|t| t.property == *prop || t.property == "all") {
                                transitions_to_start.push((prop.clone(), old_val, new_val.clone()));
                            }
                        }
                    }
                }
                for (prop, old_val, new_val) in transitions_to_start {
                    if let Some(lbox) = find_box_by_element(&self.layout, element) {
                        if let Some(tr) = lbox.style.transitions.iter().find(|t| t.property == prop || t.property == "all").cloned() {
                            self.transitions.start_transition(&ptr.to_string(), &tr, old_val, new_val);
                        }
                    }
                }
                let map = match pseudo {
                    "hover" => &mut self.hover_overrides,
                    "active" => &mut self.active_overrides,
                    "focus" => &mut self.focus_overrides,
                    _ => return,
                };
                map.insert(ptr, props.into_iter().collect());
            }
        } else {
            let old_props: Vec<(String, String)> = match pseudo {
                "hover" => self.hover_overrides.get(&ptr),
                "active" => self.active_overrides.get(&ptr),
                "focus" => self.focus_overrides.get(&ptr),
                _ => return,
            }.map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();

            match pseudo {
                "hover" => { self.hover_overrides.remove(&ptr); }
                "active" => { self.active_overrides.remove(&ptr); }
                "focus" => { self.focus_overrides.remove(&ptr); }
                _ => return,
            }

            if !old_props.is_empty() {
                // Recompute base and transition back.
                self.rebuild_style_overrides();
                self.layout = layout_document(&self.dom.document, &self.stylesheets, &self.ctx);
                if let Some(lbox) = find_box_by_element(&self.layout, element) {
                    for (prop, old_val) in old_props {
                        if let Some(base_val) = css::style_property_value(&lbox.style, &prop) {
                            if base_val != old_val {
                                if let Some(tr) = lbox.style.transitions.iter().find(|t| t.property == prop || t.property == "all").cloned() {
                                    self.transitions.start_transition(&ptr.to_string(), &tr, old_val, base_val);
                                }
                            }
                        }
                    }
                }
            }
        }
        self.rebuild_style_overrides();
        self.dirty = true;
    }

    fn handle_mouse_down(&mut self, mouse_btn: MouseButton, x: i32, y: i32) {
        let Some(target) = self.target_at(x, y) else {
            if mouse_btn == MouseButton::Left {
                // blur focus when clicking empty space
                if let Some(old) = self.focused_element.clone() {
                    self.set_pseudo_overrides(&old, "focus", false);
                    self.dispatch_event("blur", &old);
                    self.focused_element = None;
                }
            }
            return;
        };

        let btn_name = match mouse_btn {
            MouseButton::Left => "left",
            MouseButton::Right => "right",
            MouseButton::Middle => "middle",
            _ => "other",
        };
        let _ = btn_name;

        if mouse_btn == MouseButton::Left {
            self.mouse_down = true;
            self.drag_active = false;
            self.drag_start = (x as f32, y as f32);
            self.active_element = Some(target.clone());
            self.set_pseudo_overrides(&target, "active", true);
            self.dispatch_event("mousedown", &target);

            // focus management
            let focus_changed = match &self.focused_element {
                Some(old) => !Rc::ptr_eq(old, &target),
                None => true,
            };
            if focus_changed {
                if let Some(old) = self.focused_element.clone() {
                    self.set_pseudo_overrides(&old, "focus", false);
                    self.dispatch_event("blur", &old);
                }
                self.focused_element = Some(target.clone());
                self.set_pseudo_overrides(&target, "focus", true);
                self.dispatch_event("focus", &target);
            }
        } else if mouse_btn == MouseButton::Right {
            self.dispatch_event("mousedown", &target);
            self.dispatch_event("contextmenu", &target);
        } else {
            self.dispatch_event("mousedown", &target);
        }
    }

    fn handle_mouse_up(&mut self, mouse_btn: MouseButton, x: i32, y: i32) {
        let target = self.target_at(x, y);
        if mouse_btn != MouseButton::Left {
            if let Some(ref t) = target {
                self.dispatch_event("mouseup", t);
            }
            return;
        }

        let was_dragging = self.drag_active;
        let active = self.active_element.clone();
        self.mouse_down = false;
        self.drag_active = false;

        if let Some(ref t) = target {
            self.dispatch_event("mouseup", t);
        }

        if let Some(ref active_el) = active {
            self.set_pseudo_overrides(active_el, "active", false);
        }

        if was_dragging {
            let drag_target = target.clone().or(active.clone());
            if let Some(ref t) = drag_target {
                self.dispatch_event("dragend", t);
            }
            self.active_element = None;
            return;
        }

        // click if released over same/any target (simple model)
        let clicked = target.clone();
        if let Some(ref t) = target {
            self.dispatch_event("click", t);
            // double click detection
            let ptr = Rc::as_ptr(t) as usize;
            let now = Instant::now();
            let is_double = self.last_click_at.map(|at| now.duration_since(at).as_millis() < 400).unwrap_or(false)
                && self.last_click_target == Some(ptr);
            if is_double {
                self.dispatch_event("dblclick", t);
                self.last_click_at = None;
                self.last_click_target = None;
            } else {
                self.last_click_at = Some(now);
                self.last_click_target = Some(ptr);
            }
        }
        self.active_element = None;

        // Zero-script behaviours: disclosure widgets and links.
        if let Some(element) = clicked {
            self.activate_element(&element);
        }
    }

    /// Elements that can take keyboard focus, in tab order.
    fn focusable_elements(&self) -> Vec<html::Handle> {
        html::find_all(&self.dom.document, &is_focusable)
    }

    /// Move keyboard focus, updating `:focus` styles and events.
    fn focus_element(&mut self, element: Option<html::Handle>) {
        let changed = match (&self.focused_element, &element) {
            (Some(a), Some(b)) => !Rc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if !changed {
            return;
        }
        if let Some(old) = self.focused_element.clone() {
            self.set_pseudo_overrides(&old, "focus", false);
            self.dispatch_event("blur", &old);
        }
        self.focused_element = element.clone();
        if let Some(new) = element {
            self.set_pseudo_overrides(&new, "focus", true);
            self.dispatch_event("focus", &new);
            self.scroll_into_view(&new);
        }
        self.dirty = true;
    }

    fn handle_key_down(&mut self, keycode: Option<Keycode>, shift: bool, repeat: bool) {
        let Some(key) = keycode else {
            return;
        };
        match key {
            Keycode::Tab => {
                let list = self.focusable_elements();
                if list.is_empty() {
                    return;
                }
                let current = self
                    .focused_element
                    .as_ref()
                    .and_then(|f| list.iter().position(|e| Rc::ptr_eq(e, f)));
                let next = match (current, shift) {
                    (Some(i), false) => (i + 1) % list.len(),
                    (Some(i), true) => (i + list.len() - 1) % list.len(),
                    (None, false) => 0,
                    (None, true) => list.len() - 1,
                };
                self.focus_element(Some(list[next].clone()));
            }
            Keycode::Return | Keycode::KpEnter => {
                if let Some(focused) = self.focused_element.clone() {
                    self.activate_element(&focused);
                }
            }
            Keycode::Space => {
                if let Some(focused) = self.focused_element.clone() {
                    if is_checkable(&focused) {
                        self.toggle_checked(&focused);
                    } else if html::tag_name(&focused).as_deref() == Some("summary") {
                        self.activate_element(&focused);
                    } else if is_text_input(&focused) {
                        self.edit_text_input(&focused, " ");
                    } else {
                        self.activate_element(&focused);
                    }
                }
            }
            Keycode::Backspace => {
                if let Some(focused) = self.focused_element.clone() {
                    if is_text_input(&focused) {
                        self.backspace_text_input(&focused);
                    }
                }
            }
            Keycode::Escape => {
                self.focus_element(None);
            }
            Keycode::Up | Keycode::Down | Keycode::PageDown | Keycode::PageUp | Keycode::Home
            | Keycode::End => {
                let page = self.ctx.viewport_height * 0.9;
                let delta = match key {
                    Keycode::Up => 60.0,
                    Keycode::Down => -60.0,
                    Keycode::PageUp => page,
                    Keycode::PageDown => -page,
                    Keycode::Home => f32::MAX,
                    _ => -f32::MAX,
                };
                let target = (self.scroll_y - delta).clamp(0.0, self.max_scroll_y.max(0.0));
                if (target - self.scroll_y).abs() > 0.01 {
                    self.scroll_y = target;
                    self.dirty = true;
                }
            }
            _ => {
                let _ = repeat;
            }
        }
    }

    /// Printable text arriving from the platform input method.
    fn handle_text_input(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let Some(focused) = self.focused_element.clone() else {
            return;
        };
        if !is_text_input(&focused) {
            return;
        }
        self.edit_text_input(&focused, text);
    }

    fn edit_text_input(&mut self, element: &html::Handle, text: &str) {
        let mut value = html::get_attribute(element, "value").unwrap_or_default();
        for ch in text.chars() {
            if !ch.is_control() {
                value.push(ch);
            }
        }
        set_dom_attribute(element, "value", &value);
        self.dispatch_event("input", element);
        self.dirty = true;
    }

    fn backspace_text_input(&mut self, element: &html::Handle) {
        let mut value = html::get_attribute(element, "value").unwrap_or_default();
        if value.pop().is_none() {
            return;
        }
        set_dom_attribute(element, "value", &value);
        self.dispatch_event("input", element);
        self.dirty = true;
    }

    /// Move a `<select>` to its next `<option>` (wrapping around).
    fn cycle_select(&mut self, element: &html::Handle) {
        let options: Vec<html::Handle> = html::children(element)
            .into_iter()
            .filter(|c| html::tag_name(c).as_deref() == Some("option"))
            .collect();
        if options.is_empty() {
            return;
        }
        let current = options
            .iter()
            .position(|o| html::get_attribute(o, "selected").is_some());
        let next = match current {
            Some(index) => (index + 1) % options.len(),
            None => 0,
        };
        for (index, option) in options.iter().enumerate() {
            if index == next {
                set_dom_attribute(option, "selected", "");
            } else {
                remove_dom_attribute(option, "selected");
            }
        }
        self.dirty = true;
    }

    /// Toggle a checkbox, or select a radio button within its group.
    fn toggle_checked(&mut self, element: &html::Handle) {
        let input_type = html::get_attribute(element, "type")
            .unwrap_or_else(|| "text".to_string())
            .to_lowercase();
        if input_type == "radio" {
            let name = html::get_attribute(element, "name");
            let group: Vec<html::Handle> = match (&name, html::element_parent_handle(element)) {
                (Some(name), Some(parent)) => html::find_all(&parent, &|h: &html::Handle| {
                    html::tag_name(h).as_deref() == Some("input")
                        && html::get_attribute(h, "type")
                            .map(|t| t.eq_ignore_ascii_case("radio"))
                            .unwrap_or(false)
                        && html::get_attribute(h, "name").as_deref() == Some(name.as_str())
                }),
                _ => vec![element.clone()],
            };
            for other in group {
                if Rc::ptr_eq(&other, element) {
                    set_dom_attribute(&other, "checked", "");
                } else {
                    remove_dom_attribute(&other, "checked");
                }
            }
        } else if html::get_attribute(element, "checked").is_some() {
            remove_dom_attribute(element, "checked");
        } else {
            set_dom_attribute(element, "checked", "");
        }
        self.dispatch_event("change", element);
        self.dirty = true;
    }

    /// Scroll the page minimally so `element` is inside the viewport.
    fn scroll_into_view(&mut self, element: &html::Handle) {
        let Some(layout_box) = find_box_by_element(&self.layout, element) else {
            return;
        };
        let top = layout_box.rect.origin.y;
        let bottom = top + layout_box.rect.size.height;
        let view_h = self.ctx.viewport_height;
        let new_scroll = if top < self.scroll_y {
            top
        } else if bottom > self.scroll_y + view_h {
            bottom - view_h
        } else {
            return;
        };
        let target = new_scroll.clamp(0.0, self.max_scroll_y.max(0.0));
        if (target - self.scroll_y).abs() > 0.01 {
            self.scroll_y = target;
            self.dirty = true;
        }
    }

    /// Default actions of `<summary>`, `<a href>`, buttons and checkboxes.
    fn activate_element(&mut self, element: &html::Handle) {
        let element = element.clone();

        // Checkboxes and radios toggle without any script.
        if is_checkable(&element) {
            self.toggle_checked(&element);
        }

        // `<label>` forwards activation to the control it labels.
        if let Some(label) = closest_ancestor(&element, &|h: &html::Handle| {
            html::tag_name(h).as_deref() == Some("label")
        }) {
            let mut control: Option<html::Handle> = None;
            if let Some(target_id) = html::get_attribute(&label, "for") {
                let target_id = target_id.trim().to_string();
                control = html::find_all(&self.dom.document, &|h: &html::Handle| {
                    html::get_id(h).as_deref() == Some(target_id.as_str())
                })
                .into_iter()
                .next();
            }
            if control.is_none() {
                control = html::find_all(&label, &|h: &html::Handle| {
                    is_checkable(h) || is_text_input(h)
                })
                .into_iter()
                .next();
            }
            if let Some(control) = control {
                if !Rc::ptr_eq(&control, &element) {
                    if is_checkable(&control) {
                        self.toggle_checked(&control);
                    }
                    self.focus_element(Some(control));
                }
            }
        }
        // <summary> toggles the [open] state of its <details> ancestor.
        if let Some(summary) = closest_ancestor(&element, &|h: &html::Handle| {
            html::tag_name(h).as_deref() == Some("summary")
        }) {
            if let Some(details) = closest_ancestor(&summary, &|h: &html::Handle| {
                html::tag_name(h).as_deref() == Some("details")
            }) {
                if html::get_attribute(&details, "open").is_some() {
                    remove_dom_attribute(&details, "open");
                } else {
                    set_dom_attribute(&details, "open", "");
                }
                self.dirty = true;
            }
        }

        // <a href> — in-page anchors scroll, local files navigate.
        if let Some(link) = closest_ancestor(&element, &|h: &html::Handle| {
            html::tag_name(h).as_deref() == Some("a")
        }) {
            if let Some(href) = html::get_attribute(&link, "href") {
                let href = href.trim().to_string();
                if let Some(fragment) = href.strip_prefix('#') {
                    self.scroll_to_fragment(fragment);
                } else if !href.is_empty()
                    && !href.contains("://")
                    && !href.starts_with("mailto:")
                    && !href.starts_with("javascript:")
                    && !href.starts_with("tel:")
                {
                    let (file_part, fragment) = match href.split_once('#') {
                        Some((file, frag)) => (file.to_string(), Some(frag.to_string())),
                        None => (href.clone(), None),
                    };
                    if !file_part.is_empty() {
                        let path = match &self.base_dir {
                            Some(dir) => dir.join(&file_part),
                            None => PathBuf::from(&file_part),
                        };
                        if path.exists() {
                            let target = path.to_string_lossy().to_string();
                            let _ = self.handle_command(Command::Navigate { url: target });
                            if let Some(fragment) = fragment {
                                self.scroll_to_fragment(&fragment);
                            }
                            return;
                        }
                    }
                }
            }
        }

    }

    /// Handle mouse motion: update :hover state and apply hover rules.
    fn handle_mouse_move(&mut self, x: i32, y: i32) {
        self.last_pointer = Some((x, y));
        let content_y = y as f32 + self.scroll_y;
        let target = pick_box(&self.layout, x as f32, content_y).map(|b| b.element.clone());

        // Dispatch mousemove to target (or nothing)
        if let Some(ref t) = target {
            self.dispatch_event("mousemove", t);
        }

        // Drag detection / dispatch
        if self.mouse_down {
            let dx = x as f32 - self.drag_start.0;
            let dy = y as f32 - self.drag_start.1;
            if !self.drag_active && (dx * dx + dy * dy) > 16.0 {
                self.drag_active = true;
                let drag_target = self.active_element.clone().or(target.clone());
                if let Some(ref t) = drag_target {
                    self.dispatch_event("dragstart", t);
                }
            }
            if self.drag_active {
                let drag_target = self.active_element.clone().or(target.clone());
                if let Some(ref t) = drag_target {
                    self.dispatch_event("drag", t);
                }
            }
        }

        let same = match (&self.hovered_element, &target) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }

        // CSS `cursor` follows the topmost element under the pointer.
        self.cursor_name = target
            .as_ref()
            .and_then(|el| find_box_by_element(&self.layout, el))
            .map(|b| b.style.cursor.clone())
            .unwrap_or_else(|| "default".to_string());

        // Enter/leave fire for every element that joins or leaves the hover
        // chain, not just the deepest one under the pointer.
        let previous: HashSet<usize> = self
            .hover_chain
            .iter()
            .map(|el| Rc::as_ptr(el) as usize)
            .collect();
        let mut new_chain: Vec<html::Handle> = Vec::new();
        let mut cursor = target.clone();
        while let Some(el) = cursor {
            cursor = html::element_parent_handle(&el);
            new_chain.push(el);
        }
        let incoming: Vec<html::Handle> = new_chain
            .iter()
            .rev()
            .filter(|el| !previous.contains(&(Rc::as_ptr(el) as usize)))
            .cloned()
            .collect();
        let outgoing: Vec<html::Handle> = self
            .hover_chain
            .iter()
            .filter(|el| {
                !new_chain
                    .iter()
                    .any(|new_el| Rc::ptr_eq(new_el, el))
            })
            .cloned()
            .collect();

        self.set_hover_chain(target.clone());

        for el in &outgoing {
            self.dispatch_event("mouseleave", el);
            self.dispatch_event("mouseout", el);
        }
        for el in &incoming {
            self.dispatch_event("mouseenter", el);
            self.dispatch_event("mouseover", el);
        }
    }

    /// Re-evaluate the hover chain for a pointer position without dispatching
    /// motion events (used after scrolling or resizing).
    fn refresh_hover_at(&mut self, x: i32, y: i32) {
        let content_y = y as f32 + self.scroll_y;
        let target = pick_box(&self.layout, x as f32, content_y).map(|b| b.element.clone());
        self.cursor_name = target
            .as_ref()
            .and_then(|el| find_box_by_element(&self.layout, el))
            .map(|b| b.style.cursor.clone())
            .unwrap_or_else(|| "default".to_string());
        self.set_hover_chain(target);
    }

    /// Drop all hover state (the pointer left the window).
    fn clear_hover(&mut self) {
        self.last_pointer = None;
        self.cursor_name = "default".to_string();
        self.set_hover_chain(None);
    }

    /// Re-evaluate the hover chain at the last known pointer position.
    fn refresh_hover(&mut self) {
        if self.in_hover_refresh {
            return;
        }
        if let Some((x, y)) = self.last_pointer {
            self.in_hover_refresh = true;
            self.refresh_hover_at(x, y);
            self.in_hover_refresh = false;
        }
    }

    /// Recompute `:hover` styling for the hovered element, its ancestors and
    /// their subtrees, and start/reverse transitions for changed properties.
    ///
    /// Only the parts of the tree whose hover state actually changed are
    /// rescanned, so moving the pointer between two links inside the same card
    /// neither drops the card's hover state nor restyles the whole document.
    fn set_hover_chain(&mut self, hovered: Option<html::Handle>) {
        // New chain: the hovered element, then every ancestor.
        let mut chain: Vec<html::Handle> = Vec::new();
        let mut cursor = hovered.clone();
        while let Some(el) = cursor {
            cursor = html::element_parent_handle(&el);
            chain.push(el);
        }
        let new_ptrs: Vec<usize> = chain.iter().map(|el| Rc::as_ptr(el) as usize).collect();
        let old_ptrs: Vec<usize> = self
            .hover_chain
            .iter()
            .map(|el| Rc::as_ptr(el) as usize)
            .collect();
        if new_ptrs == old_ptrs {
            self.hovered_element = hovered;
            return;
        }

        let old_set: HashSet<usize> = old_ptrs.iter().copied().collect();
        let new_set: HashSet<usize> = new_ptrs.iter().copied().collect();

        // Elements that entered or left the hover chain: their subtrees are the
        // only places where `:hover` rules can have changed.
        let mut roots: Vec<html::Handle> = Vec::new();
        for el in &chain {
            if !old_set.contains(&(Rc::as_ptr(el) as usize)) {
                roots.push(el.clone());
            }
        }
        for el in &self.hover_chain {
            if !new_set.contains(&(Rc::as_ptr(el) as usize)) {
                roots.push(el.clone());
            }
        }

        let mut candidates: Vec<html::Handle> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        for el in chain.iter().chain(roots.iter()) {
            if seen.insert(Rc::as_ptr(el) as usize) {
                candidates.push(el.clone());
            }
        }
        for el in &roots {
            let tag = html::tag_name(el).unwrap_or_default();
            if tag == "html" || tag == "body" {
                // Restyling the whole page on every hover would be wasteful.
                continue;
            }
            for descendant in html::find_all(el, &|_h: &html::Handle| true) {
                if seen.insert(Rc::as_ptr(&descendant) as usize) {
                    candidates.push(descendant);
                }
            }
        }

        let previous_overrides = self.hover_overrides.clone();
        let previous_elements = self.hover_elements.clone();

        let mut rescanned: HashMap<usize, HashMap<String, String>> = HashMap::new();
        for el in &candidates {
            let ptr = Rc::as_ptr(el) as usize;
            let props = self.hover_declarations(el, &new_set);
            let entry: HashMap<String, String> = props.into_iter().collect();
            if !entry.is_empty() {
                rescanned.insert(ptr, entry);
            }
        }

        // Overrides for elements that were not rescanned come from an ancestor
        // that is still hovered, so they stay exactly as they are.
        let mut merged: HashMap<usize, HashMap<String, String>> = HashMap::new();
        for (ptr, props) in &previous_overrides {
            if !seen.contains(ptr) {
                merged.insert(*ptr, props.clone());
            }
        }

        // Anything rescanned that lost or changed a value transitions back.
        let mut removals: Vec<(usize, html::Handle, String, String)> = Vec::new();
        for (ptr, old_props) in &previous_overrides {
            if !seen.contains(ptr) {
                continue;
            }
            let Some(element) = previous_elements.get(ptr).cloned() else {
                continue;
            };
            for (prop, old_value) in old_props {
                let unchanged = rescanned
                    .get(ptr)
                    .and_then(|props| props.get(prop))
                    .map(|value| value == old_value)
                    .unwrap_or(false);
                if !unchanged {
                    removals.push((*ptr, element.clone(), prop.clone(), old_value.clone()));
                }
            }
        }

        // New or changed values transition from the current computed value.
        let mut additions: Vec<(html::Handle, String, String)> = Vec::new();
        for el in &candidates {
            let ptr = Rc::as_ptr(el) as usize;
            let Some(new_props) = rescanned.get(&ptr) else {
                continue;
            };
            let old_props = previous_overrides.get(&ptr);
            for (prop, value) in new_props {
                let changed = match old_props.and_then(|old| old.get(prop)) {
                    Some(old_value) => old_value != value,
                    None => true,
                };
                if changed {
                    additions.push((el.clone(), prop.clone(), value.clone()));
                }
            }
        }

        for (ptr, props) in rescanned {
            merged.insert(ptr, props);
        }
        self.hover_overrides = merged;
        self.hovered_element = hovered;
        self.hover_chain = chain;

        // Remember which element owns each override (needed for transitions).
        let mut elements: HashMap<usize, html::Handle> = HashMap::new();
        for ptr in self.hover_overrides.keys() {
            if let Some(el) = previous_elements.get(ptr) {
                elements.insert(*ptr, el.clone());
            }
        }
        for el in &candidates {
            let ptr = Rc::as_ptr(el) as usize;
            if self.hover_overrides.contains_key(&ptr) {
                elements.insert(ptr, el.clone());
            }
        }
        self.hover_elements = elements;

        self.rebuild_style_overrides();
        self.dirty = true;

        for (element, prop, value) in additions {
            self.maybe_start_transition_for_element(&element, &prop, &value);
        }

        if !removals.is_empty() {
            // Lay out once against the non-hovered style to find the value the
            // transition should run back to.
            self.layout = layout_document(&self.dom.document, &self.stylesheets, &self.ctx);
            for (ptr, element, prop, old_value) in removals {
                let Some(box_ref) = find_box_by_element(&self.layout, &element) else {
                    continue;
                };
                let Some(base_value) = css::style_property_value(&box_ref.style, &prop) else {
                    continue;
                };
                if base_value == old_value {
                    continue;
                }
                if let Some(transition) = box_ref
                    .style
                    .transitions
                    .iter()
                    .find(|t| t.property == prop || t.property == "all")
                    .cloned()
                {
                    self.transitions.start_transition(
                        &ptr.to_string(),
                        &transition,
                        old_value,
                        base_value,
                    );
                }
            }
        }
    }

    /// Declarations from rules whose selector needs `:hover`, evaluated with
    /// the given set of hovered elements.
    fn hover_declarations(
        &self,
        element: &html::Handle,
        hovered: &HashSet<usize>,
    ) -> Vec<(String, String)> {
        let (siblings, index) = sibling_context(element);
        let env = parser::MediaEnv::new(self.ctx.viewport_width, self.ctx.viewport_height);
        let mut matched: Vec<(u32, &parser::StyleRule)> = Vec::new();
        for sheet in &self.stylesheets {
            for rule in &sheet.rules {
                if rule.pseudo.is_some() {
                    continue;
                }
                if let Some(ref media) = rule.media {
                    if !parser::media_matches(media, &env) {
                        continue;
                    }
                }
                for sel in &rule.selectors {
                    if !selector_mentions_hover(sel) {
                        continue;
                    }
                    if selector_matches_hover(sel, element, &siblings, index, hovered) {
                        matched.push((css::selector_specificity(sel), rule));
                        break;
                    }
                }
            }
        }
        // Lowest specificity first so the strongest rule wins.
        matched.sort_by_key(|(specificity, _)| *specificity);
        let mut out: Vec<(String, String)> = Vec::new();
        for (_, rule) in matched {
            for decl in &rule.declarations {
                if decl.property.starts_with("--") {
                    continue;
                }
                let value = css::declaration_to_string(&decl.value);
                if let Some(existing) = out.iter_mut().find(|(p, _)| p == &decl.property) {
                    existing.1 = value;
                } else {
                    out.push((decl.property.clone(), value));
                }
            }
        }
        out
    }

    /// Collect declarations from pseudo-class rules that match `element`.
    fn pseudo_declarations_for(&self, element: &html::Handle, pseudo: &str) -> Vec<(String, String)> {
        let parent = html::element_parent_handle(element);
        let (siblings, index) = match parent {
            Some(p) => {
                let element_children: Vec<html::Handle> = html::children(&p)
                    .into_iter()
                    .filter(html::is_element)
                    .collect();
                let index = element_children
                    .iter()
                    .position(|h| Rc::ptr_eq(h, element))
                    .unwrap_or(0);
                (element_children, index)
            }
            None => (Vec::new(), 0),
        };

        let env = parser::MediaEnv::new(self.ctx.viewport_width, self.ctx.viewport_height);
        let mut matched: Vec<(u32, &parser::StyleRule)> = Vec::new();
        for sheet in &self.stylesheets {
            for rule in &sheet.rules {
                if rule.pseudo.is_some() {
                    continue;
                }
                if let Some(ref media) = rule.media {
                    if !parser::media_matches(media, &env) {
                        continue;
                    }
                }
                for sel in &rule.selectors {
                    if selector_matches_pseudo(sel, element, &siblings, index, pseudo) {
                        matched.push((css::selector_specificity(sel), rule));
                        break;
                    }
                }
            }
        }
        // Weakest rules first, so the most specific declaration wins.
        matched.sort_by_key(|(specificity, _)| *specificity);
        let mut out: Vec<(String, String)> = Vec::new();
        for (_, rule) in matched {
            for decl in &rule.declarations {
                if decl.property.starts_with("--") {
                    continue;
                }
                let value = css::declaration_to_string(&decl.value);
                if let Some(existing) = out.iter_mut().find(|(p, _)| p == &decl.property) {
                    existing.1 = value;
                } else {
                    out.push((decl.property.clone(), value));
                }
            }
        }
        out
    }

    fn maybe_start_transition_for_element(&mut self, element: &html::Handle, property: &str, new_value: &str) {
        let Some(box_ref) = find_box_by_element(&self.layout, element) else { return; };
        let Some(transition) = box_ref
            .style
            .transitions
            .iter()
            .find(|t| t.property == property || t.property == "all")
            .cloned()
        else { return; };
        let Some(old_value) = css::style_property_value(&box_ref.style, property) else { return; };
        if old_value == new_value { return; }
        let ptr = Rc::as_ptr(element) as usize;
        self.transitions.start_transition(&ptr.to_string(), &transition, old_value, new_value.to_string());
    }

    fn rebuild_style_overrides(&mut self) {
        let mut combined: HashMap<usize, Vec<(String, String)>> = HashMap::new();
        for (ptr, props) in &self.anim_overrides {
            combined.insert(*ptr, props.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        }
        // order: hover < focus < active < transition/animation? keep transitions last
        for (ptr, props) in &self.hover_overrides {
            let entry = combined.entry(*ptr).or_default();
            for (k, v) in props {
                if let Some(existing) = entry.iter_mut().find(|(ek, _)| ek == k) { existing.1 = v.clone(); } else { entry.push((k.clone(), v.clone())); }
            }
        }
        for (ptr, props) in &self.focus_overrides {
            let entry = combined.entry(*ptr).or_default();
            for (k, v) in props {
                if let Some(existing) = entry.iter_mut().find(|(ek, _)| ek == k) { existing.1 = v.clone(); } else { entry.push((k.clone(), v.clone())); }
            }
        }
        for (ptr, props) in &self.active_overrides {
            let entry = combined.entry(*ptr).or_default();
            for (k, v) in props {
                if let Some(existing) = entry.iter_mut().find(|(ek, _)| ek == k) { existing.1 = v.clone(); } else { entry.push((k.clone(), v.clone())); }
            }
        }
        for (ptr, props) in &self.transition_overrides {
            let entry = combined.entry(*ptr).or_default();
            for (k, v) in props {
                if let Some(existing) = entry.iter_mut().find(|(ek, _)| ek == k) { existing.1 = v.clone(); } else { entry.push((k.clone(), v.clone())); }
            }
        }
        self.ctx.style_overrides = combined;
    }

    /// Handle a mouse click: hit-test the layout, dispatch registered
    /// listeners, and run their commands.
    fn handle_click(&mut self, x: i32, y: i32) {
        let content_y = y as f32 + self.scroll_y;
        let Some(target) = pick_box(&self.layout, x as f32, content_y) else {
            return;
        };
        let element = target.element.clone();

        // Clicking a <select> (or anything inside it) cycles to the next option,
        // which is how a no-JavaScript select control behaves.
        let mut cursor = Some(element.clone());
        while let Some(current) = cursor {
            if html::tag_name(&current).as_deref() == Some("select") {
                self.cycle_select(&current);
                self.dispatch_event("change", &current);
                return;
            }
            cursor = html::element_parent_handle(&current);
        }

        // Clicking a <video> toggles playback (mpv-backed when available).
        if html::tag_name(&element).as_deref() == Some("video") {
            if let Some(src) = html::get_attribute(&element, "src").or_else(|| {
                html::children(&element)
                    .into_iter()
                    .find(|c| html::tag_name(c).as_deref() == Some("source"))
                    .and_then(|c| html::get_attribute(&c, "src"))
            }) {
                self.ctx.assets.borrow_mut().toggle_video(&src);
            }
        }
        self.dispatch_event("click", &element);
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

/// Deepest `overflow: auto|scroll` box under `(x, y)` that has hidden content.
/// Returns (element key, maximum scroll, current scroll).
fn find_scroll_container(
    root: &LayoutBox,
    x: f32,
    y: f32,
    ctx: &LayoutContext,
) -> Option<(usize, f32, f32)> {
    if !root.rect.contains(PixelPoint::new(x, y)) {
        return None;
    }
    for child in root.children.iter().rev() {
        if let Some(found) = find_scroll_container(child, x, y, ctx) {
            return Some(found);
        }
    }
    let scrolls = matches!(root.style.overflow_y, Overflow::Auto | Overflow::Scroll)
        || matches!(root.style.overflow, Overflow::Auto | Overflow::Scroll);
    if !scrolls {
        return None;
    }
    let content = root.content_rect(ctx);
    let bottom = root
        .children
        .iter()
        .map(|c| c.rect.max_y())
        .fold(content.origin.y, f32::max);
    let overflow = (bottom - content.max_y()).max(0.0);
    if overflow <= 1.0 {
        return None;
    }
    Some((
        Rc::as_ptr(&root.element) as usize,
        overflow,
        root.scroll_top,
    ))
}

/// Maximum bottom edge across the layout tree (used for scroll bounds).
fn max_bottom(root: &LayoutBox) -> f32 {
    let mut m = root.rect.max_y();
    for child in &root.children {
        m = m.max(max_bottom(child));
    }
    m
}

/// Element siblings of `element` plus its index among them.
fn sibling_context(element: &html::Handle) -> (Vec<html::Handle>, usize) {
    match html::element_parent_handle(element) {
        Some(parent) => {
            let siblings: Vec<html::Handle> = html::children(&parent)
                .into_iter()
                .filter(html::is_element)
                .collect();
            let index = siblings
                .iter()
                .position(|sibling| Rc::ptr_eq(sibling, element))
                .unwrap_or(0);
            (siblings, index)
        }
        None => (vec![element.clone()], 0),
    }
}

/// Does this selector require a `:hover` state anywhere?
fn selector_mentions_hover(selector: &sdl2htmlmaniac::css::parser::Selector) -> bool {
    use sdl2htmlmaniac::css::parser::{Selector, SimpleSelector};
    match selector {
        Selector::Compound(parts) => parts.iter().any(|part| {
            matches!(part, SimpleSelector::PseudoClass(name) if name.eq_ignore_ascii_case("hover"))
        }),
        Selector::Descendant(a, b)
        | Selector::Child(a, b)
        | Selector::AdjacentSibling(a, b)
        | Selector::GeneralSibling(a, b)
        | Selector::Not(a, b) => selector_mentions_hover(a) || selector_mentions_hover(b),
        Selector::FirstChild(inner) | Selector::LastChild(inner) => selector_mentions_hover(inner),
        Selector::NthChild(inner, _) => selector_mentions_hover(inner),
        _ => false,
    }
}

/// Match a selector while treating `:hover` as true for the elements in
/// `hovered` (the pointer's element and its ancestors).
fn selector_matches_hover(
    selector: &sdl2htmlmaniac::css::parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
    hovered: &HashSet<usize>,
) -> bool {
    use sdl2htmlmaniac::css::parser::{Selector, SimpleSelector};
    match selector {
        Selector::Compound(parts) => parts.iter().all(|part| match part {
            SimpleSelector::PseudoClass(name) if name.eq_ignore_ascii_case("hover") => {
                hovered.contains(&(Rc::as_ptr(element) as usize))
            }
            SimpleSelector::PseudoClass(_) => false,
            other => simple_matches(other, element, siblings, index),
        }),
        Selector::Descendant(ancestor, target) => {
            if !selector_matches_hover(target, element, siblings, index, hovered) {
                return false;
            }
            let mut current = html::element_parent_handle(element);
            while let Some(parent) = current {
                let (parent_siblings, parent_index) = sibling_context(&parent);
                if selector_matches_hover(
                    ancestor,
                    &parent,
                    &parent_siblings,
                    parent_index,
                    hovered,
                ) {
                    return true;
                }
                current = html::element_parent_handle(&parent);
            }
            false
        }
        Selector::Child(parent_sel, child_sel) => {
            if !selector_matches_hover(child_sel, element, siblings, index, hovered) {
                return false;
            }
            match html::element_parent_handle(element) {
                Some(parent) => {
                    let (parent_siblings, parent_index) = sibling_context(&parent);
                    selector_matches_hover(
                        parent_sel,
                        &parent,
                        &parent_siblings,
                        parent_index,
                        hovered,
                    )
                }
                None => false,
            }
        }
        Selector::AdjacentSibling(prev_sel, target) => {
            if !selector_matches_hover(target, element, siblings, index, hovered) {
                return false;
            }
            if index == 0 || index > siblings.len() {
                return false;
            }
            let previous = &siblings[index - 1];
            selector_matches_hover(prev_sel, previous, siblings, index - 1, hovered)
        }
        Selector::GeneralSibling(prev_sel, target) => {
            if !selector_matches_hover(target, element, siblings, index, hovered) {
                return false;
            }
            (0..index.min(siblings.len())).any(|i| {
                selector_matches_hover(prev_sel, &siblings[i], siblings, i, hovered)
            })
        }
        other => selector_matches_base(other, element, siblings, index),
    }
}

/// Check if a selector matches an element in a pseudo-state context.
fn selector_matches_pseudo(
    selector: &sdl2htmlmaniac::css::parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
    pseudo: &str,
) -> bool {
    use sdl2htmlmaniac::css::parser::{Selector, SimpleSelector};

    if let Selector::PseudoClass(inner, p) = selector {
        if p == pseudo {
            return selector_matches_base(inner, element, siblings, index);
        }
        return false;
    }

    if let Selector::Compound(parts) = selector {
        let has = parts.iter().any(|p| matches!(p, SimpleSelector::PseudoClass(s) if s == pseudo));
        if !has { return false; }
        return parts.iter().all(|p| match p {
            SimpleSelector::PseudoClass(s) if s == pseudo => true,
            SimpleSelector::PseudoClass(_) => false,
            other => simple_matches(other, element, siblings, index),
        });
    }

    // Descendant/child selectors ending in pseudo: support common cases.
    match selector {
        Selector::Descendant(anc, desc) => {
            if !selector_matches_pseudo(desc, element, siblings, index, pseudo) { return false; }
            let mut cur = html::element_parent_handle(element);
            while let Some(pn) = cur {
                if selector_matches_base(anc, &pn, &[], 0) { return true; }
                cur = html::element_parent_handle(&pn);
            }
            false
        }
        Selector::Child(parent_sel, child_sel) => {
            if !selector_matches_pseudo(child_sel, element, siblings, index, pseudo) { return false; }
            if let Some(pn) = html::element_parent_handle(element) {
                return selector_matches_base(parent_sel, &pn, &[], 0);
            }
            false
        }
        _ => false,
    }
}

fn selector_matches_base(
    selector: &sdl2htmlmaniac::css::parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
) -> bool {
    use sdl2htmlmaniac::css::parser::Selector;
    match selector {
        Selector::Universal => true,
        Selector::Type(tag) => html::tag_name(element).as_deref() == Some(tag.as_str()),
        Selector::Class(class) => html::has_class(element, class),
        Selector::Id(id) => html::get_id(element).as_deref() == Some(id.as_str()),
        Selector::Compound(parts) => parts.iter().all(|p| simple_matches(p, element, siblings, index)),
        Selector::Descendant(anc, desc) => {
            // desc must match element, and some ancestor must match anc
            if !selector_matches_base(desc, element, siblings, index) { return false; }
            let mut cur = html::element_parent_handle(element);
            while let Some(p) = cur {
                if selector_matches_base(anc, &p, &[], 0) { return true; }
                cur = html::element_parent_handle(&p);
            }
            false
        }
        Selector::Child(parent_sel, child_sel) => {
            if !selector_matches_base(child_sel, element, siblings, index) { return false; }
            if let Some(p) = html::element_parent_handle(element) {
                return selector_matches_base(parent_sel, &p, &[], 0);
            }
            false
        }
        _ => sdl2htmlmaniac::css::matches_selector(element, &simple_selector_fallback(selector), siblings, index),
    }
}

fn simple_matches(
    selector: &sdl2htmlmaniac::css::parser::SimpleSelector,
    element: &html::Handle,
    _siblings: &[html::Handle],
    _index: usize,
) -> bool {
    use sdl2htmlmaniac::css::parser::SimpleSelector;
    match selector {
        SimpleSelector::Universal => true,
        SimpleSelector::Type(tag) => html::tag_name(element).as_deref() == Some(tag.as_str()),
        SimpleSelector::Class(class) => html::has_class(element, class),
        SimpleSelector::Id(id) => html::get_id(element).as_deref() == Some(id.as_str()),
        SimpleSelector::AttributePresent(name) => html::get_attribute(element, name).is_some(),
        SimpleSelector::AttributeEquals(name, value) => html::get_attribute(element, name).as_deref() == Some(value.as_str()),
        SimpleSelector::AttributeIncludes(name, value) => html::get_attribute(element, name).map(|v| v.split_whitespace().any(|w| w == value)).unwrap_or(false),
        SimpleSelector::AttributeStartsWith(name, value) => html::get_attribute(element, name).map(|v| v.starts_with(value)).unwrap_or(false),
        SimpleSelector::AttributeEndsWith(name, value) => html::get_attribute(element, name).map(|v| v.ends_with(value)).unwrap_or(false),
        SimpleSelector::AttributeSubstring(name, value) => html::get_attribute(element, name).map(|v| v.contains(value)).unwrap_or(false),
        SimpleSelector::AttributeDashEquals(name, value) => html::get_attribute(element, name).map(|v| v == *value || v.starts_with(&format!("{}-", value))).unwrap_or(false),
        SimpleSelector::PseudoClass(s) if s == "hover" => true,
        SimpleSelector::PseudoClass(_) => false,
        SimpleSelector::FirstChild => _index == 0,
        SimpleSelector::LastChild => _index + 1 == _siblings.len(),
        _ => true,
    }
}

fn simple_selector_fallback(sel: &sdl2htmlmaniac::css::parser::Selector) -> String {
    use sdl2htmlmaniac::css::parser::Selector;
    match sel {
        Selector::Type(t) => t.clone(),
        Selector::Class(c) => format!(".{}", c),
        Selector::Id(id) => format!("#{}", id),
        Selector::Universal => "*".to_string(),
        _ => "*".to_string(),
    }
}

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

    let lower = path.to_lowercase();
    if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        // ABGR8888 in little-endian memory is already R,G,B,A byte order.
        image::save_buffer(path, &pixels, width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| anyhow!("cannot save screenshot: {}", e))?;
        return Ok(());
    }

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

/// Map a CSS `cursor` keyword to an SDL system cursor.
fn system_cursor(name: &str) -> SystemCursor {
    match name.trim().to_lowercase().as_str() {
        "pointer" | "hand" => SystemCursor::Hand,
        "text" | "vertical-text" => SystemCursor::IBeam,
        "move" | "all-scroll" | "grab" | "grabbing" => SystemCursor::SizeAll,
        "wait" | "progress" => SystemCursor::Wait,
        "not-allowed" | "no-drop" => SystemCursor::No,
        "crosshair" => SystemCursor::Crosshair,
        "n-resize" | "s-resize" | "ns-resize" | "row-resize" => SystemCursor::SizeNS,
        "e-resize" | "w-resize" | "ew-resize" | "col-resize" => SystemCursor::SizeWE,
        "nw-resize" | "se-resize" | "nwse-resize" => SystemCursor::SizeNWSE,
        "ne-resize" | "sw-resize" | "nesw-resize" => SystemCursor::SizeNESW,
        _ => SystemCursor::Arrow,
    }
}

/// Whether an element participates in the tab order by default.
fn is_focusable(handle: &html::Handle) -> bool {
    if html::get_attribute(handle, "disabled").is_some() {
        return false;
    }
    if let Some(tabindex) = html::get_attribute(handle, "tabindex") {
        if tabindex.trim().parse::<i32>().map(|v| v < 0).unwrap_or(false) {
            return false;
        }
        return true;
    }
    if is_text_input(handle) || is_checkable(handle) {
        return true;
    }
    if matches!(
        html::tag_name(handle).as_deref(),
        Some("a") | Some("area")
    ) {
        return html::get_attribute(handle, "href").is_some();
    }
    matches!(
        html::tag_name(handle).as_deref(),
        Some("button")
            | Some("select")
            | Some("textarea")
            | Some("summary")
            | Some("details")
            | Some("audio")
            | Some("video")
    )
}

/// Text-entry controls that accept typed characters.
fn is_text_input(handle: &html::Handle) -> bool {
    match html::tag_name(handle).as_deref() {
        Some("textarea") => true,
        Some("input") => {
            let input_type = html::get_attribute(handle, "type")
                .unwrap_or_else(|| "text".to_string())
                .to_lowercase();
            matches!(
                input_type.as_str(),
                "text" | "search" | "email" | "url" | "tel" | "password" | "number" | "date"
                    | "datetime-local" | "month" | "week" | "time" | "color" | ""
            )
        }
        _ => false,
    }
}

/// Checkbox/radio style toggles.
fn is_checkable(handle: &html::Handle) -> bool {
    if html::tag_name(handle).as_deref() != Some("input") {
        return false;
    }
    matches!(
        html::get_attribute(handle, "type")
            .unwrap_or_default()
            .to_lowercase()
            .as_str(),
        "checkbox" | "radio"
    )
}

/// Walk up from `element` (inclusive) to the nearest matching ancestor.
fn closest_ancestor<F>(element: &html::Handle, pred: &F) -> Option<html::Handle>
where
    F: Fn(&html::Handle) -> bool,
{
    let mut current = Some(element.clone());
    while let Some(node) = current {
        if pred(&node) {
            return Some(node);
        }
        current = html::element_parent_handle(&node);
    }
    None
}

/// Remove an attribute from a DOM element.
fn remove_dom_attribute(element: &html::Handle, name: &str) {
    use markup5ever::LocalName;
    use markup5ever_rcdom::NodeData;

    if let NodeData::Element { attrs, .. } = &element.data {
        let local: LocalName = name.to_lowercase().as_str().into();
        let mut borrowed = attrs.borrow_mut();
        borrowed.retain(|a| a.name.local != local);
    }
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

/// Built-in demo document: flexbox, CSS Grid with implicit rows, and a
/// running @keyframes animation.
fn demo_html() -> &'static str {
    r##"<!DOCTYPE html>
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
    #showcase {
        display: flex;
        gap: 16px;
        padding: 20px;
        color: white;
        background: #101020;
    }
    .card {
        flex: 1;
        padding: 16px;
        border-radius: 14px;
        border: 2px solid #e94560;
        background: linear-gradient(135deg, #16213e, #0f3460);
        box-shadow: 4px 6px 10px rgba(0, 0, 0, 0.6);
    }
    .card h3 { margin: 0 0 8px 0; color: #e94560; }
    .card ul { margin: 8px 0; padding-left: 24px; }
    table { border-collapse: collapse; color: white; }
    td, th { border: 1px solid #e94560; padding: 4px 10px; }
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
    <div id="showcase">
        <div class="card">
            <h3>Rounded + Gradient + Shadow</h3>
            <p>HTML tags are styled via CSS: <b>bold</b>, <i>italic</i>, <a href="#">links</a>.</p>
            <ul><li>First item</li><li>Second item</li></ul>
        </div>
        <div class="card">
            <h3>Inline SVG &amp; Images</h3>
            <svg width="96" height="64" viewBox="0 0 96 64">
                <rect width="96" height="64" rx="10" fill="#16213e"/>
                <circle cx="48" cy="32" r="22" fill="#e94560"/>
            </svg>
            <img width="96" height="64" alt="data-url image"
                 src="data:image/svg+xml;base64,PHN2ZyB4bWxucz0naHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmcnIHdpZHRoPSc5NicgaGVpZ2h0PSc2NCc+PHJlY3Qgd2lkdGg9Jzk2JyBoZWlnaHQ9JzY0JyBmaWxsPScjMGYzNDYwJy8+PGNpcmNsZSBjeD0nNDgnIGN5PSczMicgcj0nMjInIGZpbGw9JyNlOTQ1NjAnLz48L3N2Zz4=">
        </div>
        <div class="card">
            <h3>Tables</h3>
            <table>
                <tr><th>Tag</th><th>Support</th></tr>
                <tr><td>svg</td><td>yes</td></tr>
                <tr><td>video</td><td>mpv</td></tr>
            </table>
        </div>
    </div>
</body>
</html>"##
}
