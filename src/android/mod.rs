//! Android-specific main entry point and touch event handling.
//!
//! This module provides the Android version of the application:
//! - Touch event handling (no mouse translation)
//! - Touch-specific CSS pseudo-classes (:active, :hover equivalents)
//! - FPS overlay
//! - Demo loader GUI
//! - Asset-based file loading

pub mod jni;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sdl2::event::Event;
use sdl2::touch::{FingerId, TouchId};

use sdl2htmlmaniac::animation::AnimationEngine;
use sdl2htmlmaniac::assets::AssetStore;
use sdl2htmlmaniac::css::parser::StyleSheet;
use sdl2htmlmaniac::css::{self, Keyframe};
use sdl2htmlmaniac::events::{EventListener, EventSystem};
use sdl2htmlmaniac::html;
use sdl2htmlmaniac::layout::{
    find_box_by_element, layout_document, LayoutBox, LayoutContext,
};
use sdl2htmlmaniac::render;

/// Target frame time: 60 Hz.
const FRAME_BUDGET: Duration = Duration::from_micros(16_667);

/// Touch state for a single finger.
#[derive(Clone)]
struct TouchState {
    finger_id: FingerId,
    start_x: f32,
    start_y: f32,
    current_x: f32,
    current_y: f32,
    start_time: Instant,
    /// The element that was touched first (for :active state)
    active_element: Option<html::Handle>,
    /// Whether this touch has moved beyond the slop threshold
    moved: bool,
}

/// Touch event types we dispatch to listeners.
pub const TOUCH_START: &str = "touchstart";
pub const TOUCH_MOVE: &str = "touchmove";
pub const TOUCH_END: &str = "touchend";
pub const TOUCH_CANCEL: &str = "touchcancel";
pub const TAP: &str = "tap";
pub const LONG_PRESS: &str = "longpress";
pub const SWIPE: &str = "swipe";

/// Long press duration threshold (500ms).
const LONG_PRESS_THRESHOLD: Duration = Duration::from_millis(500);
/// Tap movement slop (10 pixels).
const TAP_SLOP: f32 = 10.0;
/// Swipe velocity threshold (pixels per second).
const SWIPE_VELOCITY_THRESHOLD: f32 = 500.0;

/// Manages touch state and dispatches touch events.
pub struct TouchManager {
    /// Active touches by finger ID
    touches: std::collections::HashMap<FingerId, TouchState>,
    /// Currently active (touch-down) element for :active CSS
    active_element: Option<html::Handle>,
    /// Long press timer state
    long_press_candidate: Option<(FingerId, Instant, html::Handle)>,
}

impl TouchManager {
    pub fn new() -> Self {
        Self {
            touches: std::collections::HashMap::new(),
            active_element: None,
            long_press_candidate: None,
        }
    }

    /// Handle a touch down event. Returns the element that was touched.
    pub fn on_touch_down(
        &mut self,
        finger_id: FingerId,
        x: f32,
        y: f32,
        layout: &LayoutBox,
        scroll_y: f32,
    ) -> Option<html::Handle> {
        let content_y = y + scroll_y;
        let element = pick_element_at(layout, x, content_y);

        self.touches.insert(
            finger_id,
            TouchState {
                finger_id,
                start_x: x,
                start_y: y,
                current_x: x,
                current_y: y,
                start_time: Instant::now(),
                active_element: element.clone(),
                moved: false,
            },
        );

        // Set :active state on the touched element
        if let Some(ref el) = element {
            self.active_element = Some(el.clone());
            self.long_press_candidate = Some((finger_id, Instant::now(), el.clone()));
        }

        element
    }

    /// Handle a touch move event. Returns true if the touch moved beyond slop.
    pub fn on_touch_move(&mut self, finger_id: FingerId, x: f32, y: f32) -> bool {
        if let Some(touch) = self.touches.get_mut(&finger_id) {
            touch.current_x = x;
            touch.current_y = y;
            let dx = x - touch.start_x;
            let dy = y - touch.start_y;
            if dx * dx + dy * dy > TAP_SLOP * TAP_SLOP {
                touch.moved = true;
                // Cancel long press candidate if moved
                self.long_press_candidate = None;
            }
            touch.moved
        } else {
            false
        }
    }

    /// Handle a touch up event. Returns (element, is_tap, is_long_press, velocity).
    pub fn on_touch_up(
        &mut self,
        finger_id: FingerId,
        layout: &LayoutBox,
        scroll_y: f32,
    ) -> Option<TouchResult> {
        let touch = self.touches.remove(&finger_id)?;
        let duration = touch.start_time.elapsed();

        let dx = touch.current_x - touch.start_x;
        let dy = touch.current_y - touch.start_y;
        let dist_sq = dx * dx + dy * dy;

        // Determine the element at the release point
        let content_y = touch.current_y + scroll_y;
        let release_element = pick_element_at(layout, touch.current_x, content_y);

        let is_tap = !touch.moved && dist_sq < TAP_SLOP * TAP_SLOP && duration < LONG_PRESS_THRESHOLD;
        let is_long_press = !touch.moved && duration >= LONG_PRESS_THRESHOLD;

        // Calculate velocity for swipe detection
        let velocity = if duration.as_millis() > 0 {
            let dist = dist_sq.sqrt();
            dist / duration.as_secs_f32()
        } else {
            0.0
        };
        let is_swipe = velocity > SWIPE_VELOCITY_THRESHOLD && dist_sq > TAP_SLOP * TAP_SLOP * 4.0;

        // Clear :active state
        self.active_element = None;
        self.long_press_candidate = None;

        Some(TouchResult {
            element: release_element.or(touch.active_element),
            is_tap,
            is_long_press,
            is_swipe,
            velocity,
            dx,
            dy,
            duration,
        })
    }

    /// Handle touch cancel.
    pub fn on_touch_cancel(&mut self, finger_id: FingerId) {
        self.touches.remove(&finger_id);
        self.active_element = None;
        self.long_press_candidate = None;
    }

    /// Check if a long press should fire (call periodically in the event loop).
    pub fn check_long_press(&mut self) -> Option<html::Handle> {
        if let Some((finger_id, start_time, ref element)) = self.long_press_candidate {
            if start_time.elapsed() >= LONG_PRESS_THRESHOLD {
                // Verify finger hasn't moved
                if let Some(touch) = self.touches.get(&finger_id) {
                    if !touch.moved {
                        self.long_press_candidate = None;
                        return Some(element.clone());
                    }
                }
            }
        }
        None
    }

    /// Get the currently active element (for :active CSS).
    pub fn active_element(&self) -> Option<&html::Handle> {
        self.active_element.as_ref()
    }
}

pub struct TouchResult {
    pub element: Option<html::Handle>,
    pub is_tap: bool,
    pub is_long_press: bool,
    pub is_swipe: bool,
    pub velocity: f32,
    pub dx: f32,
    pub dy: f32,
    pub duration: Duration,
}

/// Pick the topmost element at the given coordinates.
fn pick_element_at(layout: &LayoutBox, x: f32, y: f32) -> Option<html::Handle> {
    // Use the existing pick_box function from layout
    sdl2htmlmaniac::layout::pick_box(layout, x, y).map(|b| b.element.clone())
}

/// Android application state.
pub struct AndroidApp {
    dom: html::RcDom,
    stylesheets: Vec<StyleSheet>,
    keyframes: std::collections::HashMap<String, Vec<Keyframe>>,
    ctx: LayoutContext,
    layout: LayoutBox,
    events: EventSystem,
    transitions: AnimationEngine,
    touch_manager: TouchManager,
    scroll_y: f32,
    max_scroll_y: f32,
    dirty: bool,
    show_fps: bool,
    frame_times: std::collections::VecDeque<f64>,
    last_fps_update: Instant,
    fps: f64,
}

impl AndroidApp {
    pub fn new(html_source: String) -> Result<Self> {
        let dom = html::parse_html(&html_source);
        let mut stylesheets = Vec::new();
        sdl2htmlmaniac::css::parser::collect_inline_styles(&dom, &mut stylesheets, None);

        let mut keyframes = std::collections::HashMap::new();
        for sheet in &stylesheets {
            for (name, frames) in &sheet.keyframes {
                keyframes.insert(name.clone(), frames.clone());
            }
        }

        let mut ctx = LayoutContext::default();
        ctx.assets = Rc::new(RefCell::new(AssetStore::new(None)));
        let layout = layout_document(&dom.document, &stylesheets, &ctx);

        Ok(Self {
            dom,
            stylesheets,
            keyframes,
            ctx,
            layout,
            events: EventSystem::new(),
            transitions: AnimationEngine::new(),
            touch_manager: TouchManager::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            dirty: false,
            show_fps: true,
            frame_times: std::collections::VecDeque::new(),
            last_fps_update: Instant::now(),
            fps: 0.0,
        })
    }

    pub fn relayout(&mut self) {
        self.ctx.frame_epoch += 1;
        self.layout = layout_document(&self.dom.document, &self.stylesheets, &self.ctx);
        let content_bottom = self.layout.rect.max_y();
        let max_child_bottom = max_bottom(&self.layout);
        let content_h = content_bottom.max(max_child_bottom);
        self.max_scroll_y = (content_h - self.ctx.viewport_height).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        self.dirty = false;
    }

    pub fn handle_touch_down(&mut self, finger_id: FingerId, x: f32, y: f32) {
        if let Some(element) = self
            .touch_manager
            .on_touch_down(finger_id, x, y, &self.layout, self.scroll_y)
        {
            // Dispatch touchstart event
            self.dispatch_touch_event(TOUCH_START, &element);
            // Apply :active CSS
            self.set_active_state(&element, true);
            self.dirty = true;
        }
    }

    pub fn handle_touch_move(&mut self, finger_id: FingerId, x: f32, y: f32) {
        let moved = self.touch_manager.on_touch_move(finger_id, x, y);
        if moved {
            // Dispatch touchmove event on the active element
            if let Some(ref element) = self.touch_manager.active_element().cloned() {
                self.dispatch_touch_event(TOUCH_MOVE, &element);
            }
            // Scroll the document
            if let Some(touch) = self.touch_manager.touches.get(&finger_id) {
                let dy = touch.current_y - touch.start_y;
                self.scroll_y = (self.scroll_y - dy * 0.5).clamp(0.0, self.max_scroll_y);
                self.dirty = true;
            }
        }
    }

    pub fn handle_touch_up(&mut self, finger_id: FingerId) {
        if let Some(result) = self
            .touch_manager
            .on_touch_up(finger_id, &self.layout, self.scroll_y)
        {
            if let Some(ref element) = result.element {
                // Clear :active state
                self.set_active_state(element, false);

                // Dispatch touchend
                self.dispatch_touch_event(TOUCH_END, element);

                if result.is_tap {
                    self.dispatch_touch_event(TAP, element);
                    // Also dispatch click for compatibility
                    self.dispatch_touch_event("click", element);
                    // Activate element (checkbox, link, etc.)
                    self.activate_element(element);
                } else if result.is_long_press {
                    self.dispatch_touch_event(LONG_PRESS, element);
                } else if result.is_swipe {
                    self.dispatch_touch_event(SWIPE, element);
                }
            }
            self.dirty = true;
        }
    }

    pub fn handle_touch_cancel(&mut self, finger_id: FingerId) {
        self.touch_manager.on_touch_cancel(finger_id);
        if let Some(ref element) = self.touch_manager.active_element().cloned() {
            self.set_active_state(element, false);
            self.dispatch_touch_event(TOUCH_CANCEL, element);
        }
        self.dirty = true;
    }

    pub fn check_long_press(&mut self) {
        if let Some(element) = self.touch_manager.check_long_press() {
            self.dispatch_touch_event(LONG_PRESS, &element);
        }
    }

    fn dispatch_touch_event(&mut self, event: &str, element: &html::Handle) {
        let commands = self.events.dispatch(event, element);
        for command in commands {
            let _ = self.handle_command(command);
        }
    }

    fn set_active_state(&mut self, element: &html::Handle, active: bool) {
        let ptr = Rc::as_ptr(element) as usize;
        if active {
            // Apply :active pseudo-class styles
            let props = self.get_pseudo_declarations(element, "active");
            if !props.is_empty() {
                // Store as an override
                self.ctx
                    .style_overrides
                    .entry(ptr)
                    .or_default()
                    .extend(props.into_iter().map(|(k, v)| (k, v)));
            }
        } else {
            // Remove :active overrides
            if let Some(overrides) = self.ctx.style_overrides.get_mut(&ptr) {
                overrides.retain(|(k, _)| !is_active_property(k));
            }
        }
    }

    fn get_pseudo_declarations(&self, element: &html::Handle, pseudo: &str) -> Vec<(String, String)> {
        let mut result = Vec::new();
        for sheet in &self.stylesheets {
            for rule in &sheet.rules {
                if let Some(ref rule_pseudo) = rule.pseudo {
                    if rule_pseudo == pseudo {
                        // Check if selector matches (simplified: just check tag/class)
                        if self.selector_matches_simple(element, &rule.selector) {
                            for decl in &rule.declarations {
                                result.push((
                                    decl.property.clone(),
                                    css::declaration_to_string(&decl.value),
                                ));
                            }
                        }
                    }
                }
            }
        }
        result
    }

    fn selector_matches_simple(&self, element: &html::Handle, selector: &str) -> bool {
        // Simplified selector matching for :active styles
        // Handles: tag, .class, #id, tag.class
        let selector = selector.trim();
        if selector.starts_with('#') {
            let id = &selector[1..];
            return html::get_id(element).as_deref() == Some(id);
        }
        if selector.starts_with('.') {
            let class = &selector[1..];
            return html::get_classes(element).iter().any(|c| c == class);
        }
        // Tag name (possibly with .class)
        if let Some((tag, class)) = selector.split_once('.') {
            let tag_matches = html::tag_name(element).as_deref() == Some(tag);
            let class_matches = html::get_classes(element).iter().any(|c| c == class);
            return tag_matches && class_matches;
        }
        html::tag_name(element).as_deref() == Some(selector)
    }

    fn activate_element(&mut self, element: &html::Handle) {
        // Toggle checkboxes
        if is_checkable(element) {
            self.toggle_checked(element);
        }
        // Cycle selects
        let mut cursor = Some(element.clone());
        while let Some(current) = cursor {
            if html::tag_name(&current).as_deref() == Some("select") {
                self.cycle_select(&current);
                return;
            }
            cursor = html::element_parent_handle(&current);
        }
        // Handle links
        if let Some(link) = closest_ancestor(element, &|h| {
            html::tag_name(h).as_deref() == Some("a")
        }) {
            if let Some(href) = html::get_attribute(&link, "href") {
                if let Some(fragment) = href.strip_prefix('#') {
                    self.scroll_to_fragment(fragment);
                }
            }
        }
        // Handle details/summary
        if let Some(summary) = closest_ancestor(element, &|h| {
            html::tag_name(h).as_deref() == Some("summary")
        }) {
            if let Some(details) = closest_ancestor(&summary, &|h| {
                html::tag_name(h).as_deref() == Some("details")
            }) {
                if html::get_attribute(&details, "open").is_some() {
                    html::remove_dom_attribute(&details, "open");
                } else {
                    html::set_dom_attribute(&details, "open", "");
                }
                self.dirty = true;
            }
        }
    }

    fn toggle_checked(&mut self, element: &html::Handle) {
        let input_type = html::get_attribute(element, "type")
            .unwrap_or_else(|| "text".to_string())
            .to_lowercase();
        if input_type == "checkbox" {
            if html::get_attribute(element, "checked").is_some() {
                html::remove_dom_attribute(element, "checked");
            } else {
                html::set_dom_attribute(element, "checked", "");
            }
            self.dirty = true;
        }
    }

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
                html::set_dom_attribute(option, "selected", "");
            } else {
                html::remove_dom_attribute(option, "selected");
            }
        }
        self.dirty = true;
    }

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

    fn handle_command(&mut self, command: sdl2htmlmaniac::ipc::Command) -> sdl2htmlmaniac::ipc::Response {
        use sdl2htmlmaniac::ipc::{Command, Response};
        match command {
            Command::AddEventListener { selector, event, command } => {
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
            Command::SetStyle { selector, property, value } => {
                let matches = css::find_all_matches(&self.dom.document, &selector);
                for element in matches {
                    html::set_dom_attribute(&element, &format!("data-style-{}", property), &value);
                }
                self.dirty = true;
                Response::Ok
            }
            _ => Response::Error {
                message: "Command not supported on Android".to_string(),
            },
        }
    }

    pub fn tick(&mut self) {
        self.check_long_press();
        // Update FPS counter
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_fps_update).as_secs_f64();
        if elapsed >= 1.0 {
            let avg = self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
            self.fps = if avg > 0.0 { 1.0 / avg } else { 0.0 };
            self.frame_times.clear();
            self.last_fps_update = now;
        }
    }

    pub fn record_frame_time(&mut self, duration: f64) {
        self.frame_times.push_back(duration);
        if self.frame_times.len() > 60 {
            self.frame_times.pop_front();
        }
    }

    pub fn toggle_fps(&mut self) {
        self.show_fps = !self.show_fps;
    }

    pub fn render_fps_overlay(&self, renderer: &mut render::Renderer) {
        if !self.show_fps {
            return;
        }
        // Draw FPS text in the top-right corner
        // This is a simplified overlay - the full implementation would
        // use the renderer's text drawing capabilities
        let fps_text = format!("{:.1} FPS", self.fps);
        println!("FPS: {}", fps_text);
    }

    pub fn layout(&self) -> &LayoutBox {
        &self.layout
    }

    pub fn ctx(&self) -> &LayoutContext {
        &self.ctx
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }
}

fn is_checkable(element: &html::Handle) -> bool {
    if html::tag_name(element).as_deref() != Some("input") {
        return false;
    }
    let input_type = html::get_attribute(element, "type")
        .unwrap_or_else(|| "text".to_string())
        .to_lowercase();
    input_type == "checkbox" || input_type == "radio"
}

fn is_active_property(prop: &str) -> bool {
    // Properties commonly set in :active rules
    matches!(
        prop,
        "background-color" | "color" | "opacity" | "transform" | "border-color"
    )
}

fn max_bottom(layout: &LayoutBox) -> f32 {
    let mut max = layout.rect.max_y();
    for child in &layout.children {
        max = max.max(max_bottom(child));
    }
    max
}

fn closest_ancestor(
    element: &html::Handle,
    predicate: &dyn Fn(&html::Handle) -> bool,
) -> Option<html::Handle> {
    let mut cursor = html::element_parent_handle(element);
    while let Some(current) = cursor {
        if predicate(&current) {
            return Some(current.clone());
        }
        cursor = html::element_parent_handle(&current);
    }
    None
}
