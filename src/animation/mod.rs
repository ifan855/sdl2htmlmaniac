// Animation module — runs CSS transitions and keyframe animations.
// Driven by the main loop, updates element styles over time.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::css::{
    AnimationDirection, AnimationFillMode, AnimationIterationCount, Easing, Transition,
};

/// A running transition on a property.
pub struct RunningTransition {
    property: String,
    start_value: String,
    end_value: String,
    start_time: Instant,
    duration: Duration,
    delay: Duration,
    easing: Easing,
}

/// A running CSS animation.
pub struct RunningAnimation {
    start_time: Instant,
    duration: Duration,
    delay: Duration,
    iteration_count: AnimationIterationCount,
    direction: AnimationDirection,
    fill_mode: AnimationFillMode,
    easing: Easing,
    /// Keyframes as (progress 0.0–1.0, properties).
    keyframes: Vec<(f32, HashMap<String, String>)>,
}

/// The animation engine — manages all running transitions and animations.
pub struct AnimationEngine {
    transitions: HashMap<String, RunningTransition>, // key: "element_id:property"
}

impl AnimationEngine {
    pub fn new() -> Self {
        Self {
            transitions: HashMap::new(),
        }
    }

    /// Start a transition on an element.
    pub fn start_transition(
        &mut self,
        element_id: &str,
        transition: &Transition,
        from_value: String,
        to_value: String,
    ) {
        if transition.duration.to_ms() <= 0.0 {
            // Zero-duration transitions complete instantly.
            return;
        }
        let key = format!("{}:{}", element_id, transition.property);
        self.transitions.insert(
            key,
            RunningTransition {
                property: transition.property.clone(),
                start_value: from_value,
                end_value: to_value,
                start_time: Instant::now(),
                duration: Duration::from_millis(transition.duration.to_ms() as u64),
                delay: Duration::from_millis(transition.delay.to_ms() as u64),
                easing: transition.timing_function.clone(),
            },
        );
    }

    /// Cancel a transition.
    pub fn cancel_transition(&mut self, element_id: &str, property: &str) {
        let key = format!("{}:{}", element_id, property);
        self.transitions.remove(&key);
    }

    /// Whether a transition is registered for this key ("element:property").
    pub fn has_transition(&self, key: &str) -> bool {
        self.transitions.contains_key(key)
    }

    /// The property name tracked by a transition key.
    pub fn transition_property(&self, key: &str) -> Option<&str> {
        self.transitions.get(key).map(|t| t.property.as_str())
    }

    /// Update all running transitions.
    /// Returns a list of (transition key, interpolated value) updates.
    pub fn update(&mut self) -> Vec<(String, String)> {
        let mut updates = Vec::new();
        let now = Instant::now();

        let mut finished = Vec::new();
        for (key, transition) in &self.transitions {
            let elapsed = now.duration_since(transition.start_time);
            if elapsed < transition.delay {
                continue; // Still in delay
            }
            let active_time = elapsed - transition.delay;
            if active_time >= transition.duration {
                // Transition finished
                updates.push((key.clone(), transition.end_value.clone()));
                finished.push(key.clone());
                continue;
            }

            let progress = active_time.as_secs_f32() / transition.duration.as_secs_f32();
            let eased = transition.easing.evaluate(progress);
            let value = interpolate(&transition.start_value, &transition.end_value, eased);
            updates.push((key.clone(), value));
        }
        for key in finished {
            self.transitions.remove(&key);
        }

        updates
    }

    /// Check if any transitions are running.
    pub fn is_active(&self) -> bool {
        !self.transitions.is_empty()
    }
}

impl Default for AnimationEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Compute the properties of a running @keyframes animation at a point in
/// time, honoring delay, iteration count, direction, and fill mode.
/// Returns `None` when the animation is over (with `forwards`/`both` fill
/// the final keyframe is returned indefinitely).
pub fn sample_animation(
    animation: &RunningAnimation,
    now: Instant,
) -> Option<HashMap<String, String>> {
    let elapsed = now.duration_since(animation.start_time);
    let iteration_duration = animation.duration.as_secs_f32();
    if iteration_duration <= 0.0 {
        return None;
    }

    let empty = HashMap::new();

    // Backwards fill: show the first keyframe during the delay.
    if elapsed < animation.delay {
        return match animation.fill_mode {
            AnimationFillMode::Backwards | AnimationFillMode::Both => {
                sample_keyframes(&animation.keyframes, 0.0)
            }
            _ => Some(empty),
        };
    }

    let active_time = (elapsed - animation.delay).as_secs_f32();
    let total_progress = active_time / iteration_duration;

    let (iterations_done, final_progress, in_last_iteration) = match animation.iteration_count {
        AnimationIterationCount::Infinite => (total_progress, None, true),
        AnimationIterationCount::Count(n) => {
            if total_progress >= n {
                let final_progress = match animation.direction {
                    AnimationDirection::Normal | AnimationDirection::Alternate => 1.0,
                    AnimationDirection::Reverse | AnimationDirection::AlternateReverse => 0.0,
                };
                (total_progress, Some(final_progress), false)
            } else {
                (total_progress, None, true)
            }
        }
    };

    if let Some(progress) = final_progress {
        // Animation finished: honor fill mode.
        return match animation.fill_mode {
            AnimationFillMode::Forwards | AnimationFillMode::Both => {
                sample_keyframes(&animation.keyframes, progress)
            }
            _ => Some(empty),
        };
    }

    let _ = in_last_iteration;

    let iter_progress = iterations_done.fract();
    let iter_index = iterations_done.floor() as i32;

    // Apply direction.
    let directed_progress = match animation.direction {
        AnimationDirection::Normal => iter_progress,
        AnimationDirection::Reverse => 1.0 - iter_progress,
        AnimationDirection::Alternate => {
            if iter_index % 2 == 0 {
                iter_progress
            } else {
                1.0 - iter_progress
            }
        }
        AnimationDirection::AlternateReverse => {
            if iter_index % 2 == 0 {
                1.0 - iter_progress
            } else {
                iter_progress
            }
        }
    };

    let eased = animation.easing.evaluate(directed_progress);
    sample_keyframes(&animation.keyframes, eased)
}

/// Create a `RunningAnimation` from its raw parameters.
pub fn start_animation(
    duration: Duration,
    delay: Duration,
    iteration_count: AnimationIterationCount,
    direction: AnimationDirection,
    fill_mode: AnimationFillMode,
    easing: Easing,
    keyframes: Vec<(f32, HashMap<String, String>)>,
) -> RunningAnimation {
    RunningAnimation {
        start_time: Instant::now(),
        duration,
        delay,
        iteration_count,
        direction,
        fill_mode,
        easing,
        keyframes,
    }
}

/// Split a CSS value into space-separated components, keeping `fn(...)`
/// groups (which may contain spaces and commas) together.
fn split_value_tokens(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in value.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Split the argument list of one CSS function (`"1.015, 1.015"`,
/// `"10px 5px"`, `"-7px"`) into its individual arguments.
///
/// Commas and whitespace both separate arguments at this level, which is
/// what makes `scale(1, 1)` — the serialized form of a uniform `scale(1)` —
/// interpolate the same way browsers do. Without the comma split, the whole
/// `"1, 1"` string was treated as one token, `f32` parsing failed, and every
/// two-argument transform/transition snapped at 50% instead of animating.
fn split_arg_tokens(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in value.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            c if (c.is_whitespace() || c == ',') && depth == 0 => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Interpolate the argument lists of one transform/filter function, padding
/// the sides to a common argument count the way CSS does:
/// `scale(x)` ≡ `scale(x, x)`, `translate(x)` ≡ `translate(x, 0)`,
/// `skew(x)` ≡ `skew(x, 0)`.
///
/// The engine serializes a uniform `scale(1.015)` as the two-argument form,
/// while an identity expansion produces `scale(1)` — without this padding
/// the two sides "don't match" and the transition snaps at 50% again.
fn interpolate_fn_args(name: &str, from: &str, to: &str, t: f32) -> Option<String> {
    let mut a = split_arg_tokens(from);
    let mut b = split_arg_tokens(to);
    if a.len() != b.len() {
        let lower = name.to_lowercase();
        match (lower.as_str(), a.len(), b.len()) {
            ("scale", 1, n) if n > 1 => {
                let f = a[0].clone();
                a.resize(n, f);
            }
            ("scale", n, 1) if n > 1 => {
                let f = b[0].clone();
                b.resize(n, f);
            }
            ("translate", 1, n) if n > 1 => a.resize(n, "0".to_string()),
            ("translate", n, 1) if n > 1 => b.resize(n, "0".to_string()),
            ("skew", 1, n) if n > 1 => a.resize(n, "0deg".to_string()),
            ("skew", n, 1) if n > 1 => b.resize(n, "0deg".to_string()),
            _ => return None,
        }
    }
    if a.is_empty() {
        return Some(String::new());
    }
    let mut out = Vec::with_capacity(a.len());
    for (ta, tb) in a.iter().zip(b.iter()) {
        out.push(interpolate_token(ta, tb, t)?);
    }
    Some(out.join(", "))
}

/// Split `name(args)` into its name and argument text.
fn split_function(token: &str) -> Option<(String, String)> {
    let open = token.find('(')?;
    if !token.ends_with(')') || open == 0 {
        return None;
    }
    let name = token[..open].to_string();
    let args = token[open + 1..token.len() - 1].to_string();
    Some((name, args))
}

/// Parse `<number><unit>` such as `12px`, `45deg`, `1.05` or `50%`.
fn number_with_unit(token: &str) -> Option<(f32, String)> {
    let split = token
        .find(|c: char| c.is_alphabetic() || c == '%')
        .unwrap_or(token.len());
    let (number, unit) = token.split_at(split);
    let value = number.trim().parse::<f32>().ok()?;
    Some((value, unit.to_string()))
}

fn format_number(value: f32) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if (rounded - rounded.trunc()).abs() < f32::EPSILON {
        format!("{}", rounded as i64)
    } else {
        format!("{}", rounded)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Interpolate one component of a value list.
fn interpolate_token(from: &str, to: &str, t: f32) -> Option<String> {
    if from == to {
        return Some(from.to_string());
    }
    if let (Some(c1), Some(c2)) = (
        crate::css::values::Color::parse(from),
        crate::css::values::Color::parse(to),
    ) {
        let r = lerp(c1.r as f32, c2.r as f32, t).round() as u8;
        let g = lerp(c1.g as f32, c2.g as f32, t).round() as u8;
        let b = lerp(c1.b as f32, c2.b as f32, t).round() as u8;
        let a = lerp(c1.a, c2.a, t);
        return Some(format!("rgba({}, {}, {}, {:.3})", r, g, b, a));
    }
    if let (Some((name_a, args_a)), Some((name_b, args_b))) =
        (split_function(from), split_function(to))
    {
        if name_a.eq_ignore_ascii_case(&name_b) {
            // Interpolate the function's argument list (comma-aware and
            // padded, so `scale(1)` ↔ `scale(1.015, 1.015)` animates like a
            // browser instead of swapping at the midpoint).
            let inner = interpolate_fn_args(&name_a, &args_a, &args_b, t)?;
            return Some(format!("{}({})", name_a, inner));
        }
        return None;
    }
    if let (Some((v1, u1)), Some((v2, u2))) = (number_with_unit(from), number_with_unit(to)) {
        if u1.eq_ignore_ascii_case(&u2) {
            return Some(format!("{}{}", format_number(lerp(v1, v2, t)), u1));
        }
        // A zero of one unit can adopt the other side's unit.
        if v1 == 0.0 {
            return Some(format!("{}{}", format_number(lerp(0.0, v2, t)), u2));
        }
        if v2 == 0.0 {
            return Some(format!("{}{}", format_number(lerp(v1, 0.0, t)), u1));
        }
        return None;
    }
    None
}

/// Interpolate two same-shaped value lists (transform, filter, shadows, ...).
fn interpolate_value(from: &str, to: &str, t: f32) -> Option<String> {
    let a = split_value_tokens(from);
    let b = split_value_tokens(to);
    if a.len() != b.len() {
        return None;
    }
    if a.is_empty() {
        return Some("none".to_string());
    }
    let mut out = Vec::with_capacity(a.len());
    for (ta, tb) in a.iter().zip(b.iter()) {
        out.push(interpolate_token(ta, tb, t)?);
    }
    Some(out.join(" "))
}

/// The identity value of one transform/filter function, e.g. `translateY(0px)`.
/// Only transforms and filters are expanded: other functions (`url(...)`,
/// gradients) have no meaningful identity and keep the swap fallback.
fn identity_function(token: &str) -> Option<String> {
    let (name, args) = split_function(token)?;
    let lower = name.to_lowercase();
    let known = [
        "translate", "translatex", "translatey", "translate3d",
        "scale", "scalex", "scaley", "scale3d",
        "rotate", "rotatex", "rotatey", "rotatez", "rotate3d",
        "skew", "skewx", "skewy",
        "matrix", "matrix3d",
        "blur", "brightness", "contrast", "grayscale", "sepia",
        "invert", "saturate", "hue-rotate", "opacity",
    ];
    if !known.contains(&lower.as_str()) {
        return None;
    }
    let scale_like = lower.starts_with("scale");
    // Split on commas as well as whitespace so `scale(1, 1)` /
    // `translate(10px, 5px)` keep the same argument count on both sides.
    let parts = split_arg_tokens(&args);
    if parts.is_empty() {
        return Some(format!("{}({})", name, if scale_like { "1" } else { "0" }));
    }
    let identity: Vec<String> = parts
        .iter()
        .map(|arg| {
            let unit = number_with_unit(arg).map(|(_, unit)| unit).unwrap_or_default();
            if scale_like {
                format!("1{}", unit)
            } else {
                format!("0{}", unit)
            }
        })
        .collect();
    Some(format!("{}({})", name, identity.join(", ")))
}

/// Replace `none` with the identity form of the other side's function list.
fn expand_none(side: &str, other: &str) -> Option<String> {
    if !side.trim().eq_ignore_ascii_case("none") {
        return Some(side.to_string());
    }
    let tokens = split_value_tokens(other);
    if tokens.is_empty() {
        return Some("none".to_string());
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut all_functions = true;
    for token in &tokens {
        match identity_function(token) {
            Some(value) => out.push(value),
            None => all_functions = false,
        }
    }
    if all_functions {
        return Some(out.join(" "));
    }
    // Shadow-like lists (`none` → `0 4px 12px rgba(...)`) fade in from zeros.
    let mut shadow_like = Vec::with_capacity(tokens.len());
    for token in &tokens {
        if let Some(color) = crate::css::values::Color::parse(token) {
            let _ = color;
            shadow_like.push("rgba(0, 0, 0, 0)".to_string());
        } else if let Some((_, unit)) = number_with_unit(token) {
            shadow_like.push(format!("0{}", unit));
        } else {
            return None;
        }
    }
    Some(shadow_like.join(" "))
}

/// Interpolate between two value strings.
/// Supports colors, numbers, lengths, and function lists (`transform`,
/// `filter`, shadows) so hover transitions animate instead of snapping.
pub fn interpolate(from: &str, to: &str, t: f32) -> String {
    let t = t.clamp(0.0, 1.0);

    // `none` is the identity for transform/filter lists (e.g. a card that
    // lifts by 4px on hover transitions from `translateY(0px)`).
    if from.trim().eq_ignore_ascii_case("none") || to.trim().eq_ignore_ascii_case("none") {
        if let (Some(a), Some(b)) = (expand_none(from, to), expand_none(to, from)) {
            if let Some(value) = interpolate_value(&a, &b, t) {
                return value;
            }
        }
    }

    // Try color interpolation
    if let (Some(c1), Some(c2)) = (
        crate::css::values::Color::parse(from),
        crate::css::values::Color::parse(to),
    ) {
        let r = (c1.r as f32 + (c2.r as f32 - c1.r as f32) * t) as u8;
        let g = (c1.g as f32 + (c2.g as f32 - c1.g as f32) * t) as u8;
        let b = (c1.b as f32 + (c2.b as f32 - c1.b as f32) * t) as u8;
        let a = c1.a + (c2.a - c1.a) * t;
        return format!("rgba({}, {}, {}, {:.3})", r, g, b, a);
    }

    // Transform/filter/shorthand value lists.
    if let Some(value) = interpolate_value(from, to, t) {
        return value;
    }

    // Try length interpolation (px)
    if from.ends_with("px") && to.ends_with("px") {
        if let (Ok(v1), Ok(v2)) = (
            from.trim_end_matches("px").parse::<f32>(),
            to.trim_end_matches("px").parse::<f32>(),
        ) {
            let v = v1 + (v2 - v1) * t;
            return format!("{}px", v);
        }
    }

    // Try plain number interpolation
    if let (Ok(v1), Ok(v2)) = (from.parse::<f32>(), to.parse::<f32>()) {
        let v = v1 + (v2 - v1) * t;
        return v.to_string();
    }

    // Non-interpolable: swap at 50%
    if t < 0.5 {
        from.to_string()
    } else {
        to.to_string()
    }
}

/// Sample keyframes at a given progress (0.0 to 1.0).
/// Returns the interpolated properties.
pub fn sample_keyframes(
    keyframes: &[(f32, HashMap<String, String>)],
    progress: f32,
) -> Option<HashMap<String, String>> {
    if keyframes.is_empty() {
        return None;
    }
    if keyframes.len() == 1 {
        return Some(keyframes[0].1.clone());
    }

    // Find the surrounding keyframes
    let mut before: Option<&(f32, HashMap<String, String>)> = None;
    let mut after: Option<&(f32, HashMap<String, String>)> = None;

    for kf in keyframes {
        if kf.0 <= progress {
            before = Some(kf);
        }
        if kf.0 >= progress && after.is_none() {
            after = Some(kf);
        }
    }

    match (before, after) {
        (Some(b), Some(a)) => {
            if b.0 == a.0 {
                return Some(b.1.clone());
            }
            let local_t = (progress - b.0) / (a.0 - b.0);
            let mut result = HashMap::new();
            for (prop, from_val) in &b.1 {
                if let Some(to_val) = a.1.get(prop) {
                    result.insert(prop.clone(), interpolate(from_val, to_val, local_t));
                } else {
                    result.insert(prop.clone(), from_val.clone());
                }
            }
            for (prop, to_val) in &a.1 {
                if !result.contains_key(prop) {
                    result.insert(prop.clone(), to_val.clone());
                }
            }
            Some(result)
        }
        (Some(b), None) => Some(b.1.clone()),
        (None, Some(a)) => Some(a.1.clone()),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::Time;
    use crate::css::values::TimeUnit;
    use std::time::Duration;

    fn frames() -> Vec<(f32, HashMap<String, String>)> {
        vec![
            (0.0, [("opacity".to_string(), "0".to_string())].into()),
            (1.0, [("opacity".to_string(), "1".to_string())].into()),
        ]
    }

    #[test]
    fn interpolate_numbers_and_colors() {
        assert!((interpolate("0", "1", 0.5).parse::<f32>().unwrap() - 0.5).abs() < 1e-5);
        assert_eq!(interpolate("10px", "20px", 0.5), "15px");
        // red → blue at 50% is a purple-ish color
        let c = interpolate("rgb(255,0,0)", "rgb(0,0,255)", 0.5);
        assert!(c.starts_with("rgba("));
        // Non-interpolable values flip at the midpoint.
        assert_eq!(interpolate("solid", "dashed", 0.4), "solid");
        assert_eq!(interpolate("solid", "dashed", 0.6), "dashed");
    }

    /// The engine serializes a uniform `scale(1.015)` as the two-argument
    /// `scale(1.015, 1.015)`; a hover transition from `none` must expand to
    /// a matching argument count and animate, not swap at the midpoint.
    #[test]
    fn interpolate_none_to_two_arg_scale() {
        let to = "translateY(-7px) scale(1.015, 1.015)";
        for t in [0.1f32, 0.25, 0.4, 0.6, 0.9] {
            let v = interpolate("none", to, t);
            assert!(
                !v.eq_ignore_ascii_case("none") && !v.contains("1.015"),
                "t={}: mid-transition value must be interpolated, got {:?}",
                t,
                v
            );
            let mid = interpolate("none", to, 0.5);
            assert!(mid.starts_with("translateY(-3.5px) scale(1.007"), "got {:?}", mid);
        }
    }

    /// Single-argument forms must pad to the other side's argument count
    /// (`scale(x)` ≡ `scale(x, x)`), including through a `none` identity.
    #[test]
    fn interpolate_arg_count_padding() {
        let v = interpolate("scale(1)", "scale(1.015, 1.015)", 0.5);
        assert!(v.starts_with("scale(1.007"), "got {:?}", v);
        let v = interpolate("translate(10px)", "translate(30px, 8px)", 0.5);
        assert!(v.starts_with("translate(20px, 4px"), "got {:?}", v);
        let v = interpolate("none", "translate(20px, 8px)", 0.5);
        assert!(v.starts_with("translate(10px, 4px"), "got {:?}", v);
        // A uniform scale end value against a `none` start: identity expands
        // to the two-argument form and animates.
        let v = interpolate("none", "scale(2, 2)", 0.25);
        assert!(v.starts_with("scale(1.25, 1.25"), "got {:?}", v);
    }

    /// The hover lift demo flow: none → translateY(-7px) scale(1.015) over
    /// eased progress must produce monotonically moving intermediate values
    /// in both directions (forward and the reverse transition on unhover).
    #[test]
    fn hover_lift_transition_interpolates_forward_and_back() {
        let end = "translateY(-7px) scale(1.015, 1.015)";
        let forward: Vec<String> = [0.0f32, 0.2, 0.5, 0.8, 1.0]
            .iter()
            .map(|&t| interpolate("none", end, t))
            .collect();
        assert!(forward[0].contains("translateY(0px"), "start at identity, got {:?}", forward[0]);
        assert!(forward[4].contains("translateY(-7px"), "end value kept, got {:?}", forward[4]);
        // Distinct intermediate frames prove the animation actually moves.
        let uniq: std::collections::HashSet<&String> = forward.iter().collect();
        assert_eq!(uniq.len(), forward.len(), "no duplicated frames: {:?}", forward);

        let back: Vec<String> = [0.2f32, 0.5, 0.8]
            .iter()
            .map(|&t| interpolate(end, "none", t))
            .collect();
        for v in &back {
            assert!(
                !v.eq_ignore_ascii_case("none") && !v.contains("-7px"),
                "reverse transition must interpolate, got {:?}",
                v
            );
        }
    }

    #[test]
    fn sample_keyframes_progress() {
        let f = frames();
        let at_start = sample_keyframes(&f, 0.0).unwrap();
        assert_eq!(at_start.get("opacity").unwrap(), "0");
        let at_end = sample_keyframes(&f, 1.0).unwrap();
        assert_eq!(at_end.get("opacity").unwrap(), "1");
        let mid = sample_keyframes(&f, 0.5).unwrap();
        assert!((mid.get("opacity").unwrap().parse::<f32>().unwrap() - 0.5).abs() < 1e-5);
        assert!(sample_keyframes(&[], 0.5).is_none());
    }

    #[test]
    fn transitions_update_and_finish() {
        let mut engine = AnimationEngine::new();
        let transition = Transition {
            property: "opacity".to_string(),
            duration: Time(50.0, TimeUnit::Ms),
            timing_function: Easing::Linear,
            delay: Time(0.0, TimeUnit::Ms),
        };
        engine.start_transition("elem1", &transition, "0".into(), "1".into());
        assert!(engine.has_transition("elem1:opacity"));

        // Simulate time passing beyond the duration.
        std::thread::sleep(Duration::from_millis(70));
        let updates = engine.update();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].0, "elem1:opacity");
        assert_eq!(updates[0].1, "1");
        assert!(!engine.has_transition("elem1:opacity"), "finished transition removed");
        assert!(!engine.is_active());
    }

    #[test]
    fn zero_duration_transition_skipped() {
        let mut engine = AnimationEngine::new();
        let transition = Transition {
            property: "color".to_string(),
            duration: Time(0.0, TimeUnit::Ms),
            timing_function: Easing::Linear,
            delay: Time(0.0, TimeUnit::Ms),
        };
        engine.start_transition("e", &transition, "red".into(), "blue".into());
        assert!(!engine.is_active());
    }

    #[test]
    fn animation_backwards_fill_during_delay() {
        let run = start_animation(
            Duration::from_millis(100),
            Duration::from_millis(50), // delay
            AnimationIterationCount::Count(1.0),
            AnimationDirection::Normal,
            AnimationFillMode::Both,
            Easing::Linear,
            frames(),
        );
        // Immediately after creation we are inside the delay window:
        // backwards fill applies the first keyframe.
        let props = sample_animation(&run, Instant::now()).unwrap();
        assert_eq!(props.get("opacity").unwrap(), "0");
    }

    #[test]
    fn animation_forwards_fill_after_finish() {
        let run = start_animation(
            Duration::from_millis(100),
            Duration::ZERO,
            AnimationIterationCount::Count(1.0),
            AnimationDirection::Normal,
            AnimationFillMode::Forwards,
            Easing::Linear,
            frames(),
        );
        // Finished long ago: forwards fill keeps the last keyframe.
        let props = sample_animation(&run, Instant::now() + Duration::from_secs(10)).unwrap();
        assert_eq!(props.get("opacity").unwrap(), "1");
    }

    #[test]
    fn animation_without_fill_ends_empty() {
        let run = start_animation(
            Duration::from_millis(100),
            Duration::ZERO,
            AnimationIterationCount::Count(1.0),
            AnimationDirection::Normal,
            AnimationFillMode::None,
            Easing::Linear,
            frames(),
        );
        let props = sample_animation(&run, Instant::now() + Duration::from_secs(10)).unwrap();
        assert!(props.is_empty(), "no fill mode: nothing after finish");
    }

    #[test]
    fn animation_alternate_reverses_odd_iterations() {
        let run = start_animation(
            Duration::from_millis(1000),
            Duration::ZERO,
            AnimationIterationCount::Infinite,
            AnimationDirection::Alternate,
            AnimationFillMode::None,
            Easing::Linear,
            frames(),
        );
        // 10 ms into the second (odd) iteration: alternate plays backwards,
        // so progress is near the END keyframe.
        let props = sample_animation(&run, Instant::now() + Duration::from_millis(1010)).unwrap();
        let opacity: f32 = props.get("opacity").unwrap().parse().unwrap();
        assert!(opacity > 0.9, "second iteration should run reversed, got {}", opacity);
    }
}
