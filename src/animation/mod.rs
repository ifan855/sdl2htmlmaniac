// Animation module — runs CSS transitions and keyframe animations.
// Driven by a timer, updates element styles over time.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::css::{Animation, AnimationDirection, AnimationFillMode, AnimationIterationCount, Easing, Time, Transition};

/// A running transition on a property.
struct RunningTransition {
    property: String,
    start_value: String,
    end_value: String,
    start_time: Instant,
    duration: Duration,
    delay: Duration,
    easing: Easing,
}

/// A running CSS animation.
struct RunningAnimation {
    name: String,
    keyframes: Vec<(f32, HashMap<String, String>)>, // (progress 0.0-1.0, properties)
    start_time: Instant,
    duration: Duration,
    delay: Duration,
    iteration_count: AnimationIterationCount,
    direction: AnimationDirection,
    fill_mode: AnimationFillMode,
    easing: Easing,
}

/// The animation engine — manages all running transitions and animations.
pub struct AnimationEngine {
    transitions: HashMap<String, RunningTransition>, // key: "element_id:property"
    animations: HashMap<String, RunningAnimation>,   // key: "element_id:animation_name"
}

impl AnimationEngine {
    pub fn new() -> Self {
        Self {
            transitions: HashMap::new(),
            animations: HashMap::new(),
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

    /// Start a CSS animation on an element.
    pub fn start_animation(
        &mut self,
        element_id: &str,
        animation: &Animation,
        keyframes: Vec<(f32, HashMap<String, String>)>,
    ) {
        let key = format!("{}:{}", element_id, animation.name);
        self.animations.insert(
            key,
            RunningAnimation {
                name: animation.name.clone(),
                keyframes,
                start_time: Instant::now(),
                duration: Duration::from_millis(animation.duration.to_ms() as u64),
                delay: Duration::from_millis(animation.delay.to_ms() as u64),
                iteration_count: animation.iteration_count,
                direction: animation.direction,
                fill_mode: animation.fill_mode,
                easing: animation.timing_function.clone(),
            },
        );
    }

    /// Cancel a transition.
    pub fn cancel_transition(&mut self, element_id: &str, property: &str) {
        let key = format!("{}:{}", element_id, property);
        self.transitions.remove(&key);
    }

    /// Cancel an animation.
    pub fn cancel_animation(&mut self, element_id: &str, name: &str) {
        let key = format!("{}:{}", element_id, name);
        self.animations.remove(&key);
    }

    /// Update all running animations/transitions.
    /// Returns a list of (element_id, property, new_value) updates to apply.
    pub fn update(&mut self) -> Vec<(String, String, String)> {
        let mut updates = Vec::new();
        let now = Instant::now();

        // Update transitions
        let mut finished_transitions = Vec::new();
        for (key, transition) in &self.transitions {
            let elapsed = now.duration_since(transition.start_time);
            if elapsed < transition.delay {
                continue; // Still in delay
            }
            let active_time = elapsed - transition.delay;
            if active_time >= transition.duration {
                // Transition finished
                updates.push((
                    key.clone(),
                    transition.property.clone(),
                    transition.end_value.clone(),
                ));
                finished_transitions.push(key.clone());
                continue;
            }

            let progress = active_time.as_secs_f32() / transition.duration.as_secs_f32();
            let eased = transition.easing.evaluate(progress);
            let value = interpolate(&transition.start_value, &transition.end_value, eased);
            updates.push((key.clone(), transition.property.clone(), value));
        }
        for key in finished_transitions {
            self.transitions.remove(&key);
        }

        // Update animations
        let mut finished_animations = Vec::new();
        for (key, animation) in &self.animations {
            let elapsed = now.duration_since(animation.start_time);
            if elapsed < animation.delay {
                continue;
            }
            let active_time = elapsed - animation.delay;

            let iteration_duration = animation.duration.as_secs_f32();
            if iteration_duration <= 0.0 {
                continue;
            }
            let total_progress = active_time.as_secs_f32() / iteration_duration;

            let (iter_count, iter_progress) = match animation.iteration_count {
                AnimationIterationCount::Infinite => (total_progress, total_progress.fract()),
                AnimationIterationCount::Count(n) => {
                    if total_progress >= n {
                        // Animation finished
                        let final_progress = match animation.direction {
                            AnimationDirection::Normal => 1.0,
                            AnimationDirection::Reverse => 0.0,
                            AnimationDirection::Alternate => {
                                if (n as i32) % 2 == 0 { 0.0 } else { 1.0 }
                            }
                            AnimationDirection::AlternateReverse => {
                                if (n as i32) % 2 == 0 { 1.0 } else { 0.0 }
                            }
                        };
                        updates.push((key.clone(), "animation-fill".to_string(), final_progress.to_string()));
                        finished_animations.push(key.clone());
                        continue;
                    }
                    (total_progress, total_progress.fract())
                }
            };

            let _ = iter_count;
            // Apply direction
            let directed_progress = match animation.direction {
                AnimationDirection::Normal => iter_progress,
                AnimationDirection::Reverse => 1.0 - iter_progress,
                AnimationDirection::Alternate => {
                    if (iter_count as i32) % 2 == 0 {
                        iter_progress
                    } else {
                        1.0 - iter_progress
                    }
                }
                AnimationDirection::AlternateReverse => {
                    if (iter_count as i32) % 2 == 0 {
                        1.0 - iter_progress
                    } else {
                        iter_progress
                    }
                }
            };

            let eased = animation.easing.evaluate(directed_progress);

            // Interpolate between keyframes
            if let Some(props) = sample_keyframes(&animation.keyframes, eased) {
                for (prop, value) in props {
                    updates.push((key.clone(), prop, value));
                }
            }
        }
        for key in finished_animations {
            self.animations.remove(&key);
        }

        updates
    }

    /// Check if any animations/transitions are running.
    pub fn is_active(&self) -> bool {
        !self.transitions.is_empty() || !self.animations.is_empty()
    }
}

/// Interpolate between two value strings.
/// Supports colors, lengths, numbers, and opacity.
fn interpolate(from: &str, to: &str, t: f32) -> String {
    let t = t.clamp(0.0, 1.0);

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

    // Try length interpolation (px)
    if let (Ok(v1), Ok(v2)) = (
        from.trim_end_matches("px").parse::<f32>(),
        to.trim_end_matches("px").parse::<f32>(),
    ) {
        if from.ends_with("px") && to.ends_with("px") {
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
fn sample_keyframes(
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
