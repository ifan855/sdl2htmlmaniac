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

/// Interpolate between two value strings.
/// Supports colors, px lengths, and numbers.
pub fn interpolate(from: &str, to: &str, t: f32) -> String {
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
