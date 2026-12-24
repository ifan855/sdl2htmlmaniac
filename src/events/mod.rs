// Events module — command-based event listener system.
// Instead of registering JavaScript functions, you register commands
// that the renderer executes when events fire.

use std::collections::HashMap;

use markup5ever_rcdom::Handle;

use crate::css;
use crate::html;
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
}

impl EventSystem {
    pub fn new() -> Self {
        Self {
            listeners: HashMap::new(),
        }
    }

    /// Register an event listener.
    pub fn add_listener(&mut self, listener: EventListener) {
        let event_list = self
            .listeners
            .entry(listener.event.clone())
            .or_default();
        event_list.push(listener);
    }

    /// Remove all listeners for a given selector and event.
    pub fn remove_listeners(&mut self, selector: &str, event: &str) {
        if let Some(event_list) = self.listeners.get_mut(event) {
            event_list.retain(|l| l.selector != selector);
        }
    }

    /// Dispatch an event on a target element. Returns the commands to run.
    ///
    /// Listeners match with the real CSS selector engine (ids, classes, tag
    /// names, compounds like `.box.title`, …) rather than string equality.
    pub fn dispatch(&self, event: &str, target: &Handle) -> Vec<Command> {
        let mut commands = Vec::new();
        let Some(event_list) = self.listeners.get(event) else {
            return commands;
        };

        // Determine the target's sibling list for positional selectors.
        let parent = html::element_parent_handle(target);
        let (siblings, index) = match parent {
            Some(p) => {
                let element_children: Vec<Handle> = html::children(&p)
                    .into_iter()
                    .filter(html::is_element)
                    .collect();
                let index = element_children
                    .iter()
                    .position(|h| std::rc::Rc::ptr_eq(h, target))
                    .unwrap_or(0);
                (element_children, index)
            }
            None => (Vec::new(), 0),
        };

        for listener in event_list {
            if css::matches_selector(target, &listener.selector, &siblings, index) {
                commands.push(listener.command.clone());
            }
        }
        commands
    }

    /// Get all registered listeners (for debugging/inspection).
    pub fn all_listeners(&self) -> Vec<&EventListener> {
        self.listeners.values().flatten().collect()
    }
}

impl Default for EventSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// A short selector string identifying an element for display purposes:
/// `#id` when available, else the first `.class`, else the tag name.
pub fn describe_target(element: &Handle) -> String {
    if let Some(id) = html::get_id(element) {
        return format!("#{}", id);
    }
    if let Some(class) = html::get_classes(element).first() {
        return format!(".{}", class);
    }
    html::tag_name(element).unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::Command;

    /// Parse a document and return (dom, body). The RcDom must stay alive
    /// for as long as any Handle from it is used: markup5ever_rcdom's Drop
    /// tears down children of still-referenced nodes.
    fn doc() -> (crate::html::RcDom, markup5ever_rcdom::Handle) {
        let dom = crate::html::parse_html(
            "<body><button id='b1' class='btn'>Go</button><button id='b2' class='btn'>Stop</button></body>",
        );
        let body = crate::html::find_first_by_tag(&dom.document, "body").unwrap();
        (dom, body)
    }

    fn body_children(body: &markup5ever_rcdom::Handle) -> Vec<Handle> {
        crate::html::children(body)
            .into_iter()
            .filter(crate::html::is_element)
            .collect()
    }

    #[test]
    fn dispatch_matches_by_real_selector() {
        let (_dom, body) = doc();
        let mut events = EventSystem::new();
        events.add_listener(EventListener {
            selector: "#b1".into(),
            event: "click".into(),
            command: Command::Ping,
        });
        events.add_listener(EventListener {
            selector: ".btn".into(),
            event: "click".into(),
            command: Command::SetStyle {
                selector: ".btn".into(),
                property: "color".into(),
                value: "red".into(),
            },
        });

        let children = body_children(&body);

        // Clicking b1 fires both #b1 and .btn listeners.
        let cmds = events.dispatch("click", &children[0]);
        assert_eq!(cmds.len(), 2);

        // Clicking b2 fires only the .btn listener — real selector matching,
        // not string equality against a target description.
        let cmds = events.dispatch("click", &children[1]);
        assert_eq!(cmds.len(), 1);
        assert!(matches!(cmds[0], Command::SetStyle { .. }));
    }

    #[test]
    fn remove_listeners() {
        let (_dom, body) = doc();
        let mut events = EventSystem::new();
        events.add_listener(EventListener {
            selector: ".btn".into(),
            event: "click".into(),
            command: Command::Ping,
        });
        events.add_listener(EventListener {
            selector: ".btn".into(),
            event: "hover".into(),
            command: Command::Ping,
        });
        events.remove_listeners(".btn", "click");

        let children = body_children(&body);
        assert!(events.dispatch("click", &children[0]).is_empty());
        // The hover listener survives.
        assert_eq!(events.dispatch("hover", &children[0]).len(), 1);
    }

    #[test]
    fn describe_target_prefers_id() {
        let (_dom, body) = doc();
        let children = body_children(&body);
        assert_eq!(describe_target(&children[0]), "#b1");
    }
}
