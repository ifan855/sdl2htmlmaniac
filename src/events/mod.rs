// Events module — command-based event listener system.
// Instead of registering JavaScript functions, you register commands
// that the renderer executes when events fire.

use std::collections::HashMap;

use crate::ipc::Command;

/// An event listener registration: when `event` fires on elements
/// matching `selector`, execute `command`.
#[derive(Debug, Clone)]
pub struct EventListener {
    pub selector: String,
    pub event: String,
    pub command: Command,
}

/// The event system — manages registered listeners and dispatches events.
pub struct EventSystem {
    /// Map of event type to list of listeners
    listeners: HashMap<String, Vec<EventListener>>,
    /// Map of element selectors to their registered listeners (for removal)
    by_selector: HashMap<String, Vec<usize>>, // indices into a flat list
}

impl EventSystem {
    pub fn new() -> Self {
        Self {
            listeners: HashMap::new(),
            by_selector: HashMap::new(),
        }
    }

    /// Register an event listener.
    pub fn add_listener(&mut self, listener: EventListener) {
        let event_list = self
            .listeners
            .entry(listener.event.clone())
            .or_insert_with(Vec::new);
        event_list.push(listener.clone());

        self.by_selector
            .entry(listener.selector.clone())
            .or_insert_with(Vec::new)
            .push(event_list.len() - 1);
    }

    /// Remove all listeners for a given selector and event.
    pub fn remove_listeners(&mut self, selector: &str, event: &str) {
        if let Some(event_list) = self.listeners.get_mut(event) {
            event_list.retain(|l| l.selector != selector);
        }
        self.by_selector.remove(selector);
    }

    /// Dispatch an event. Returns the commands to execute.
    pub fn dispatch(&self, event: &str, target_selector: &str) -> Vec<Command> {
        let mut commands = Vec::new();
        if let Some(event_list) = self.listeners.get(event) {
            for listener in event_list {
                if selector_matches(&listener.selector, target_selector) {
                    commands.push(listener.command.clone());
                }
            }
        }
        commands
    }

    /// Get all registered listeners (for debugging/inspection).
    pub fn all_listeners(&self) -> Vec<&EventListener> {
        self.listeners.values().flatten().collect()
    }
}

/// Simple selector matching for event targets.
/// Supports: #id, .class, tag, and universal *.
fn selector_matches(pattern: &str, target: &str) -> bool {
    let pattern = pattern.trim();
    let target = target.trim();

    if pattern == "*" {
        return true;
    }
    if pattern == target {
        return true;
    }
    // TODO: more sophisticated matching (descendant, etc.)
    false
}
