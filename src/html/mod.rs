use html5ever::driver::ParseOpts;
use html5ever::tendril::TendrilSink;
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::parse_document;

pub use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Parse an HTML string into an RcDom.
pub fn parse_html(html: &str) -> RcDom {
    let opts = ParseOpts {
        tree_builder: TreeBuilderOpts {
            drop_doctype: true,
            ..Default::default()
        },
        ..Default::default()
    };

    parse_document(RcDom::default(), opts)
        .from_utf8()
        .read_from(&mut html.as_bytes())
        .unwrap()
}

/// Parse HTML from a file path.
pub fn parse_html_file(path: &str) -> anyhow::Result<RcDom> {
    let html = std::fs::read_to_string(path)?;
    Ok(parse_html(&html))
}

// ---------------------------------------------------------------------------
// DOM helper functions operating on markup5ever_rcdom's Handle (Rc<Node>)
// ---------------------------------------------------------------------------

/// Get the tag name of an element node, or None if not an element.
pub fn tag_name(handle: &Handle) -> Option<String> {
    match &handle.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

/// Get an attribute value by name.
pub fn get_attribute(handle: &Handle, attr_name: &str) -> Option<String> {
    match &handle.data {
        NodeData::Element { attrs, .. } => {
            let attrs = attrs.borrow();
            attrs
                .iter()
                .find(|a| a.name.local.as_ref() == attr_name)
                .map(|a| a.value.to_string())
        }
        _ => None,
    }
}

/// Check if an element has a given class.
pub fn has_class(handle: &Handle, class: &str) -> bool {
    get_attribute(handle, "class")
        .map(|c| c.split_whitespace().any(|c| c == class))
        .unwrap_or(false)
}

/// Get all classes of an element.
pub fn get_classes(handle: &Handle) -> Vec<String> {
    get_attribute(handle, "class")
        .map(|c| c.split_whitespace().map(String::from).collect())
        .unwrap_or_default()
}

/// Get the id of an element.
pub fn get_id(handle: &Handle) -> Option<String> {
    get_attribute(handle, "id")
}

/// Get text content of a text node.
pub fn get_text(handle: &Handle) -> Option<String> {
    match &handle.data {
        NodeData::Text { contents } => Some(contents.borrow().to_string()),
        _ => None,
    }
}

/// Check if a node is an element.
pub fn is_element(handle: &Handle) -> bool {
    matches!(handle.data, NodeData::Element { .. })
}

/// Check if a node is a text node.
pub fn is_text(handle: &Handle) -> bool {
    matches!(handle.data, NodeData::Text { .. })
}

/// Get children of a node.
pub fn children(handle: &Handle) -> Vec<Handle> {
    handle.children.borrow().iter().cloned().collect()
}

/// Walk all descendants (depth-first, includes self).
pub fn walk<F>(handle: &Handle, f: &mut F)
where
    F: FnMut(&Handle),
{
    f(handle);
    for child in children(handle) {
        walk(&child, f);
    }
}

/// Walk all descendant elements (depth-first, includes self if element).
pub fn walk_elements<F>(handle: &Handle, f: &mut F)
where
    F: FnMut(&Handle),
{
    if is_element(handle) {
        f(handle);
    }
    for child in children(handle) {
        walk_elements(&child, f);
    }
}

/// Find first element by tag name (depth-first).
pub fn find_first_by_tag(handle: &Handle, tag: &str) -> Option<Handle> {
    if tag_name(handle).as_deref() == Some(tag) {
        return Some(handle.clone());
    }
    for child in children(handle) {
        if let Some(found) = find_first_by_tag(&child, tag) {
            return Some(found);
        }
    }
    None
}

/// Find all elements matching a predicate.
pub fn find_all<F>(handle: &Handle, pred: &F) -> Vec<Handle>
where
    F: Fn(&Handle) -> bool,
{
    let mut result = Vec::new();
    fn inner<F>(handle: &Handle, pred: &F, result: &mut Vec<Handle>)
    where
        F: Fn(&Handle) -> bool,
    {
        if pred(handle) {
            result.push(handle.clone());
        }
        for child in children(handle) {
            inner(&child, pred, result);
        }
    }
    inner(handle, pred, &mut result);
    result
}

/// Get the concatenated text content of a node and its descendants.
pub fn text_content(handle: &Handle) -> String {
    match &handle.data {
        NodeData::Text { contents } => contents.borrow().to_string(),
        NodeData::Comment { .. } => String::new(),
        _ => {
            let mut result = String::new();
            for child in children(handle) {
                result.push_str(&text_content(&child));
            }
            result
        }
    }
}

/// Collect the direct text children of an element, trimmed and joined with a
/// single space. Mirrors exactly what the renderer draws for the element's
/// own text, so layout height estimates and rendered text stay in sync.
pub fn direct_text(handle: &Handle) -> String {
    let mut parts: Vec<String> = Vec::new();
    for child in children(handle) {
        if let Some(text) = get_text(&child) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    parts.join(" ")
}

/// Get the parent of a node, if it is still alive.
/// Reads the parent Cell safely by taking the value out and putting it back.
pub fn element_parent_handle(handle: &Handle) -> Option<Handle> {
    let parent = handle.parent.take();
    let result = parent.as_ref().and_then(|w| w.upgrade());
    handle.parent.set(parent);
    result
}
