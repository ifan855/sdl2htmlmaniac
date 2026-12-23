use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sdl2::event::{Event, WindowEvent};
use sdl2::mouse::{MouseButton, MouseWheelDirection};

use sdl2htmlmaniac::animation::{self, AnimationEngine};
use sdl2htmlmaniac::assets::AssetStore;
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
                Event::MouseButtonDown { mouse_btn, x, y, .. } => {
                    app.handle_mouse_down(mouse_btn, x, y);
                }
                Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                    app.handle_mouse_up(mouse_btn, x, y);
                }
                Event::MouseMotion { x, y, .. } => {
                    app.handle_mouse_move(x, y);
                }
                Event::MouseWheel { x, y, direction, .. } => {
                    let (dx, dy) = match direction {
                        MouseWheelDirection::Normal => (x as f32 * 40.0, -y as f32 * 40.0),
                        MouseWheelDirection::Flipped => (-x as f32 * 40.0, y as f32 * 40.0),
                        _ => (x as f32 * 40.0, -y as f32 * 40.0),
                    };
                    app.handle_wheel(dx, dy);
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
            dirty: false,
        })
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

    fn handle_wheel(&mut self, dx: f32, dy: f32) {
        self.scroll_by(dy);
        // Dispatch wheel event on hovered/pointed element if any.
        if let Some(ref el) = self.hovered_element.clone() {
            self.dispatch_event("wheel", el);
        } else {
            // best-effort: no element known
        }
        // After scroll, refresh hover under last known position is not tracked; leave as-is.
        self.dirty = true;
        let _ = dx;
    }

    fn target_at(&self, x: i32, y: i32) -> Option<html::Handle> {
        let content_y = y as f32 + self.scroll_y;
        pick_box(&self.layout, x as f32, content_y).map(|b| b.element.clone())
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
    }

    /// Handle mouse motion: update :hover state and apply hover rules.
    fn handle_mouse_move(&mut self, x: i32, y: i32) {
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
        let old = self.hovered_element.clone();
        self.hovered_element = target.clone();

        if let Some(ref old_el) = old {
            self.set_pseudo_overrides(old_el, "hover", false);
            self.dispatch_event("mouseleave", old_el);
            self.dispatch_event("mouseout", old_el);
        }

        if let Some(ref new_el) = target {
            self.set_pseudo_overrides(new_el, "hover", true);
            self.dispatch_event("mouseenter", new_el);
            self.dispatch_event("mouseover", new_el);
        }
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

        let mut out: Vec<(String, String)> = Vec::new();
        for sheet in &self.stylesheets {
            for rule in &sheet.rules {
                let mut matches = false;
                for sel in &rule.selectors {
                    if selector_matches_pseudo(sel, element, &siblings, index, pseudo) {
                        matches = true;
                        break;
                    }
                }
                if matches {
                    for decl in &rule.declarations {
                        let val = css::declaration_to_string(&decl.value);
                        if let Some(existing) = out.iter_mut().find(|(p, _)| p == &decl.property) {
                            existing.1 = val;
                        } else {
                            out.push((decl.property.clone(), val));
                        }
                    }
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

/// Maximum bottom edge across the layout tree (used for scroll bounds).
fn max_bottom(root: &LayoutBox) -> f32 {
    let mut m = root.rect.max_y();
    for child in &root.children {
        m = m.max(max_bottom(child));
    }
    m
}

/// Check if a selector matches an element in a pseudo-state context.
fn selector_matches_pseudo(
    selector: &crate::css::parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
    pseudo: &str,
) -> bool {
    use crate::css::parser::{Selector, SimpleSelector};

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
    selector: &crate::css::parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
) -> bool {
    use crate::css::parser::Selector;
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
        _ => crate::css::matches_selector(element, &simple_selector_fallback(selector), siblings, index),
    }
}

fn simple_matches(
    selector: &crate::css::parser::SimpleSelector,
    element: &html::Handle,
    _siblings: &[html::Handle],
    _index: usize,
) -> bool {
    use crate::css::parser::SimpleSelector;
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

fn simple_selector_fallback(sel: &crate::css::parser::Selector) -> String {
    use crate::css::parser::Selector;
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
