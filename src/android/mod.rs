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

use anyhow::Result;

use crate::animation::AnimationEngine;
use crate::assets::AssetStore;
use crate::css::parser::{self, StyleSheet};
use crate::css::{self, Keyframe};
use crate::events::{EventListener, EventSystem};
use crate::html;
use crate::layout::{
    find_box_by_element, layout_document, LayoutBox, LayoutContext, PixelPoint,
};
use crate::render;

/// Touch state for a single finger.
#[derive(Clone)]
struct TouchState {
    finger_id: i64,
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
    touches: std::collections::HashMap<i64, TouchState>,
    /// Currently active (touch-down) element for :active CSS
    active_element: Option<html::Handle>,
    /// Long press timer state
    long_press_candidate: Option<(i64, Instant, html::Handle)>,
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
        finger_id: i64,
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
    pub fn on_touch_move(&mut self, finger_id: i64, x: f32, y: f32) -> bool {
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
        finger_id: i64,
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
    pub fn on_touch_cancel(&mut self, finger_id: i64) {
        self.touches.remove(&finger_id);
        self.active_element = None;
        self.long_press_candidate = None;
    }

    /// Check if a long press should fire (call periodically in the event loop).
    pub fn check_long_press(&mut self) -> Option<html::Handle> {
        let (finger_id, start_time, element) = self.long_press_candidate.clone()?;
        if start_time.elapsed() >= LONG_PRESS_THRESHOLD {
            if let Some(touch) = self.touches.get(&finger_id) {
                if !touch.moved {
                    self.long_press_candidate = None;
                    return Some(element);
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

    pick_box(layout, x, y).map(|b| b.element.clone())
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
    /// Touch :active overrides, transition interpolations and @keyframes
    /// samples, merged (in that priority order) into `ctx.style_overrides`
    /// by `rebuild_style_overrides`. AndroidApp has no paint-only hot-swap
    /// path like the desktop App, so animated values reach the tree through
    /// relayouts.
    active_overrides: std::collections::HashMap<usize, std::collections::HashMap<String, String>>,
    active_bases: std::collections::HashMap<(usize, String), String>,
    transition_overrides: std::collections::HashMap<usize, std::collections::HashMap<String, String>>,
    anim_overrides: std::collections::HashMap<usize, std::collections::HashMap<String, String>>,
    keyframe_runs: Vec<(usize, crate::animation::RunningAnimation)>,
    started_animations: std::collections::HashSet<(usize, String)>,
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
        collect_inline_styles(&dom, &mut stylesheets);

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
            active_overrides: std::collections::HashMap::new(),
            active_bases: std::collections::HashMap::new(),
            transition_overrides: std::collections::HashMap::new(),
            anim_overrides: std::collections::HashMap::new(),
            keyframe_runs: Vec::new(),
            started_animations: std::collections::HashSet::new(),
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
        self.start_animations();
        let content_bottom = self.layout.rect.max_y();
        let max_child_bottom = max_bottom(&self.layout);
        let content_h = content_bottom.max(max_child_bottom);
        self.max_scroll_y = (content_h - self.ctx.viewport_height).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        self.dirty = false;
    }

    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.ctx.viewport_width = width;
        self.ctx.viewport_height = height;
    }

    pub fn handle_touch_down(&mut self, finger_id: i64, x: f32, y: f32) {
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

    pub fn handle_touch_move(&mut self, finger_id: i64, x: f32, y: f32) {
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

    pub fn handle_touch_up(&mut self, finger_id: i64) {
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

    pub fn handle_touch_cancel(&mut self, finger_id: i64) {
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
            let props = self.get_pseudo_declarations(element, "active");
            if props.is_empty() {
                return;
            }
            // Capture pre-:active base values and line up transitions
            // BEFORE the overrides are installed (the next relayout would
            // bake them into the tree, losing the bases). A base already
            // captured by an earlier touch in the same press cycle is kept
            // (re-capture would read a mid-transition tree value).
            let mut to_start: Vec<(String, String, String)> = Vec::new();
            if let Some(b) = find_box_by_element(&self.layout, element) {
                for (prop, new_val) in &props {
                    if let Some(base) = css::style_property_value(&b.style, prop) {
                        self.active_bases
                            .entry((ptr, prop.clone()))
                            .or_insert_with(|| base.clone());
                        if &base != new_val
                            && b.style
                                .transitions
                                .iter()
                                .any(|t| t.property == *prop || t.property == "all")
                        {
                            to_start.push((prop.clone(), base, new_val.clone()));
                        }
                    }
                }
            }
            for (prop, from, to) in to_start {
                if let Some(b) = find_box_by_element(&self.layout, element) {
                    if let Some(tr) = b
                        .style
                        .transitions
                        .iter()
                        .find(|t| t.property == prop || t.property == "all")
                        .cloned()
                    {
                        let key = ptr.to_string();
                        self.transitions
                            .start_transition_on(&key, &prop, &tr, from, to);
                    }
                }
            }
            self.active_overrides.insert(ptr, props.into_iter().collect());
            if self.rebuild_style_overrides() {
                self.dirty = true;
            }
        } else {
            let old_props: Vec<(String, String)> = self
                .active_overrides
                .get(&ptr)
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            self.active_overrides.remove(&ptr);
            // Reverse transitions back to the captured bases, starting from
            // what is on screen (the running interpolation when the finger
            // lifts mid-transition).
            let mut to_start: Vec<(String, String, String)> = Vec::new();
            for (prop, old_val) in &old_props {
                if let Some(base) = self.active_bases.get(&(ptr, prop.clone())).cloned() {
                    let start = self
                        .transition_overrides
                        .get(&ptr)
                        .and_then(|m| m.get(prop))
                        .cloned()
                        .unwrap_or_else(|| old_val.clone());
                    if start != base {
                        to_start.push((prop.clone(), start, base));
                    }
                }
            }
            for (prop, from, to) in to_start {
                if let Some(b) = find_box_by_element(&self.layout, element) {
                    if let Some(tr) = b
                        .style
                        .transitions
                        .iter()
                        .find(|t| t.property == prop || t.property == "all")
                        .cloned()
                    {
                        let key = ptr.to_string();
                        self.transitions
                            .start_transition_on(&key, &prop, &tr, from, to);
                    }
                }
            }
            if self.rebuild_style_overrides() {
                self.dirty = true;
            }
        }
    }

    /// Merge the touch/transition/keyframe override sources into
    /// `ctx.style_overrides` (later sources win per property). Returns
    /// whether the merged map changed.
    fn rebuild_style_overrides(&mut self) -> bool {
        let mut combined: std::collections::HashMap<usize, Vec<(String, String)>> =
            std::collections::HashMap::new();
        for source in [
            &self.active_overrides,
            &self.transition_overrides,
            &self.anim_overrides,
        ] {
            for (ptr, props) in source.iter() {
                let entry = combined.entry(*ptr).or_default();
                for (k, v) in props {
                    if let Some(existing) = entry.iter_mut().find(|(ek, _)| ek == k) {
                        existing.1 = v.clone();
                    } else {
                        entry.push((k.clone(), v.clone()));
                    }
                }
            }
        }
        if combined == self.ctx.style_overrides {
            return false;
        }
        self.ctx.style_overrides = combined;
        true
    }

    /// Start @keyframes animations for elements that newly match, mirroring
    /// the desktop App (runs persist across relayouts via `started_animations`).
    fn start_animations(&mut self) {
        fn collect<'a>(
            b: &'a LayoutBox,
            keyframes: &std::collections::HashMap<String, Vec<Keyframe>>,
            out: &mut Vec<(html::Handle, &'a css::Animation)>,
        ) {
            for animation in &b.style.animations {
                if keyframes.contains_key(&animation.name) {
                    out.push((b.element.clone(), animation));
                }
            }
            for child in &b.children {
                collect(child, keyframes, out);
            }
        }

        let mut to_start: Vec<(html::Handle, &css::Animation)> = Vec::new();
        collect(&self.layout, &self.keyframes, &mut to_start);

        for (element, animation) in to_start {
            let ptr = Rc::as_ptr(&element) as usize;
            let key = (ptr, animation.name.clone());
            if self.started_animations.contains(&key) {
                continue;
            }
            let Some(frames_src) = self.keyframes.get(&animation.name) else {
                continue;
            };
            let mut frames: Vec<(f32, std::collections::HashMap<String, String>)> = Vec::new();
            for kf in frames_src {
                let progress = parser::keyframe_progress(&kf.selector);
                let mut props = std::collections::HashMap::new();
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
            let run = crate::animation::start_animation(
                Duration::from_millis(animation.duration.to_ms().max(0.0) as u64),
                Duration::from_millis(animation.delay.to_ms().max(0.0) as u64),
                animation.iteration_count,
                animation.direction,
                animation.fill_mode,
                animation.timing_function.clone(),
                frames,
            );
            self.started_animations.insert(key);
            self.keyframe_runs.push((ptr, run));
        }
    }

    /// Advance @keyframes animations and transitions; merge the results
    /// into `ctx.style_overrides` and schedule a relayout when they moved.
    /// (No paint-only hot-swap path here like desktop, so animated values
    /// bake in through relayout — correct, if less frugal.)
    fn tick_animations(&mut self) {
        let now = Instant::now();
        let mut changed = false;

        // @keyframes samples
        let mut anim_map: std::collections::HashMap<
            usize,
            std::collections::HashMap<String, String>,
        > = std::collections::HashMap::new();
        for (ptr, run) in &self.keyframe_runs {
            if let Some(props) = crate::animation::sample_animation(run, now) {
                if !props.is_empty() {
                    anim_map.entry(*ptr).or_default().extend(props);
                }
            }
        }
        if anim_map != self.anim_overrides {
            self.anim_overrides = anim_map;
            changed = true;
        }

        // Transition interpolations
        let updates = self.transitions.update();
        for (key, value) in &updates {
            if let Some((ptr_s, prop)) = key.rsplit_once(':') {
                if let Ok(ptr) = ptr_s.parse::<usize>() {
                    let entry = self.transition_overrides.entry(ptr).or_default();
                    if entry.get(prop) != Some(value) {
                        entry.insert(prop.to_string(), value.clone());
                        changed = true;
                    }
                }
            }
        }
        // Drop finished transitions; release their :active bases once the
        // touch that started them is over.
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
            if let Some(props) = self.transition_overrides.get_mut(&ptr) {
                props.remove(&prop);
                if props.is_empty() {
                    self.transition_overrides.remove(&ptr);
                }
            }
            let still_active = self
                .active_overrides
                .get(&ptr)
                .map(|m| m.contains_key(&prop))
                .unwrap_or(false);
            if !still_active {
                self.active_bases.remove(&(ptr, prop));
            }
            changed = true;
        }

        if changed && self.rebuild_style_overrides() {
            self.dirty = true;
        }
    }

    fn get_pseudo_declarations(&self, element: &html::Handle, pseudo: &str) -> Vec<(String, String)> {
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
                for selector in &rule.selectors {
                    if selector_matches_pseudo(selector, element, &siblings, index, pseudo) {
                        matched.push((css::selector_specificity(selector), rule));
                        break;
                    }
                }
            }
        }

        matched.sort_by_key(|(specificity, _)| *specificity);
        let mut result: Vec<(String, String)> = Vec::new();
        for (_, rule) in matched {
            for decl in &rule.declarations {
                if decl.property.starts_with("--") {
                    continue;
                }
                let value = css::declaration_to_string(&decl.value);
                if let Some(existing) = result.iter_mut().find(|(p, _)| p == &decl.property) {
                    existing.1 = value;
                } else {
                    result.push((decl.property.clone(), value));
                }
            }
        }
        result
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
                    remove_dom_attribute(&details, "open");
                } else {
                    set_dom_attribute(&details, "open", "");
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
                remove_dom_attribute(element, "checked");
            } else {
                set_dom_attribute(element, "checked", "");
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
                set_dom_attribute(option, "selected", "");
            } else {
                remove_dom_attribute(option, "selected");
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

    fn handle_command(&mut self, command: crate::ipc::Command) -> crate::ipc::Response {
        use crate::ipc::{Command, Response};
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
                    set_dom_attribute(&element, &format!("data-style-{}", property), &value);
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
        self.tick_animations();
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

    pub fn render_fps_overlay(&self, _renderer: &mut render::Renderer) {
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

fn collect_inline_styles(dom: &html::RcDom, stylesheets: &mut Vec<StyleSheet>) {
    let style_elements = html::find_all(&dom.document, &|h| {
        html::tag_name(h).as_deref() == Some("style")
    });
    for style_el in style_elements {
        let css_text = html::text_content(&style_el);
        if !css_text.trim().is_empty() {
            stylesheets.push(StyleSheet::parse(&css_text));
        }
    }
}

fn remove_dom_attribute(element: &html::Handle, name: &str) {
    use markup5ever::LocalName;
    use markup5ever_rcdom::NodeData;

    if let NodeData::Element { attrs, .. } = &element.data {
        let local: LocalName = name.to_lowercase().as_str().into();
        let mut borrowed = attrs.borrow_mut();
        borrowed.retain(|a| a.name.local != local);
    }
}

fn set_dom_attribute(element: &html::Handle, name: &str, value: &str) {
    use markup5ever::{Attribute, LocalName, Namespace, QualName};
    use markup5ever_rcdom::NodeData;

    if let NodeData::Element { attrs, .. } = &element.data {
        let local: LocalName = name.to_lowercase().as_str().into();
        let mut borrowed = attrs.borrow_mut();
        if let Some(existing) = borrowed.iter_mut().find(|a| a.name.local == local) {
            existing.value = value.into();
        } else {
            borrowed.push(Attribute {
                name: QualName {
                    prefix: None,
                    ns: Namespace::from(""),
                    local,
                },
                value: value.into(),
            });
        }
    }
}

fn selector_matches_pseudo(
    selector: &parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
    pseudo: &str,
) -> bool {
    use parser::{Selector, SimpleSelector};

    if let Selector::PseudoClass(inner, p) = selector {
        if p == pseudo {
            return selector_matches_base(inner, element, siblings, index);
        }
        return false;
    }

    if let Selector::Compound(parts) = selector {
        let has = parts
            .iter()
            .any(|p| matches!(p, SimpleSelector::PseudoClass(s) if s == pseudo));
        if !has {
            return false;
        }
        return parts.iter().all(|p| match p {
            SimpleSelector::PseudoClass(s) if s == pseudo => true,
            SimpleSelector::PseudoClass(_) => false,
            other => simple_matches(other, element, siblings, index),
        });
    }

    match selector {
        Selector::Descendant(anc, desc) => {
            if !selector_matches_pseudo(desc, element, siblings, index, pseudo) {
                return false;
            }
            let mut current = html::element_parent_handle(element);
            while let Some(parent) = current {
                if selector_matches_base(anc, &parent, &[], 0) {
                    return true;
                }
                current = html::element_parent_handle(&parent);
            }
            false
        }
        Selector::Child(parent_selector, child_selector) => {
            if !selector_matches_pseudo(child_selector, element, siblings, index, pseudo) {
                return false;
            }
            if let Some(parent) = html::element_parent_handle(element) {
                return selector_matches_base(parent_selector, &parent, &[], 0);
            }
            false
        }
        _ => false,
    }
}

fn selector_matches_base(
    selector: &parser::Selector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
) -> bool {
    use parser::Selector;
    match selector {
        Selector::Universal => true,
        Selector::Type(tag) => html::tag_name(element).as_deref() == Some(tag.as_str()),
        Selector::Class(class) => html::has_class(element, class),
        Selector::Id(id) => html::get_id(element).as_deref() == Some(id.as_str()),
        Selector::Compound(parts) => parts
            .iter()
            .all(|p| simple_matches(p, element, siblings, index)),
        Selector::Descendant(anc, desc) => {
            if !selector_matches_base(desc, element, siblings, index) {
                return false;
            }
            let mut current = html::element_parent_handle(element);
            while let Some(parent) = current {
                if selector_matches_base(anc, &parent, &[], 0) {
                    return true;
                }
                current = html::element_parent_handle(&parent);
            }
            false
        }
        Selector::Child(parent_selector, child_selector) => {
            if !selector_matches_base(child_selector, element, siblings, index) {
                return false;
            }
            if let Some(parent) = html::element_parent_handle(element) {
                return selector_matches_base(parent_selector, &parent, &[], 0);
            }
            false
        }
        _ => css::matches_selector(
            element,
            &simple_selector_fallback(selector),
            siblings,
            index,
        ),
    }
}

fn simple_matches(
    selector: &parser::SimpleSelector,
    element: &html::Handle,
    siblings: &[html::Handle],
    index: usize,
) -> bool {
    use parser::SimpleSelector;
    match selector {
        SimpleSelector::Universal => true,
        SimpleSelector::Type(tag) => html::tag_name(element).as_deref() == Some(tag.as_str()),
        SimpleSelector::Class(class) => html::has_class(element, class),
        SimpleSelector::Id(id) => html::get_id(element).as_deref() == Some(id.as_str()),
        SimpleSelector::AttributePresent(name) => html::get_attribute(element, name).is_some(),
        SimpleSelector::AttributeEquals(name, value) => {
            html::get_attribute(element, name).as_deref() == Some(value.as_str())
        }
        SimpleSelector::AttributeIncludes(name, value) => html::get_attribute(element, name)
            .map(|v| v.split_whitespace().any(|w| w == value))
            .unwrap_or(false),
        SimpleSelector::AttributeStartsWith(name, value) => html::get_attribute(element, name)
            .map(|v| v.starts_with(value))
            .unwrap_or(false),
        SimpleSelector::AttributeEndsWith(name, value) => html::get_attribute(element, name)
            .map(|v| v.ends_with(value))
            .unwrap_or(false),
        SimpleSelector::AttributeSubstring(name, value) => html::get_attribute(element, name)
            .map(|v| v.contains(value))
            .unwrap_or(false),
        SimpleSelector::AttributeDashEquals(name, value) => html::get_attribute(element, name)
            .map(|v| v == *value || v.starts_with(&format!("{}-", value)))
            .unwrap_or(false),
        SimpleSelector::FirstChild => index == 0,
        SimpleSelector::LastChild => index + 1 == siblings.len(),
        _ => true,
    }
}

fn simple_selector_fallback(selector: &parser::Selector) -> String {
    use parser::Selector;
    match selector {
        Selector::Type(tag) => tag.clone(),
        Selector::Class(class) => format!(".{}", class),
        Selector::Id(id) => format!("#{}", id),
        Selector::Universal => "*".to_string(),
        _ => "*".to_string(),
    }
}
