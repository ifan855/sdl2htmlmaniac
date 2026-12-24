pub mod parser;
pub mod values;

use std::collections::HashMap;
use std::rc::Rc;

use markup5ever_rcdom::Handle;

use crate::html;
use parser::{Declaration, Selector, SimpleSelector, StyleSheet};

pub use parser::{DeclarationValue, Nth, StyleRule};
pub use values::{Angle, Color, Easing, Length, Time, Transform};

// ---------------------------------------------------------------------------
// CSS Variables (custom properties) storage
// ---------------------------------------------------------------------------

/// Stores CSS custom properties (--var-name: value) with inheritance.
#[derive(Debug, Clone, Default)]
pub struct CssVariables {
    /// Map of variable name (e.g. "--main-color") to its raw value string
    vars: HashMap<String, String>,
}

impl CssVariables {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a variable. Returns the previous value if any.
    pub fn set(&mut self, name: String, value: String) -> Option<String> {
        self.vars.insert(name, value)
    }

    /// Get a variable's raw value.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(|s| s.as_str())
    }

    /// Resolve a var(--name) reference, with optional fallback.
    /// Returns the resolved value string, or None if not found.
    pub fn resolve(&self, var_ref: &str) -> Option<String> {
        // var_ref should be like "--name" or "--name, fallback"
        let parts: Vec<&str> = var_ref.splitn(2, ',').collect();
        let name = parts[0].trim();
        if let Some(value) = self.vars.get(name) {
            Some(value.clone())
        } else if parts.len() > 1 {
            Some(parts[1].trim().to_string())
        } else {
            None
        }
    }

    /// Merge another set of variables (e.g. inherited from parent).
    /// Existing keys in self are NOT overwritten.
    pub fn inherit_from(&mut self, parent: &CssVariables) {
        for (k, v) in &parent.vars {
            self.vars.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    /// Iterate over all variables.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.vars.iter()
    }
}

// ---------------------------------------------------------------------------
// Computed style for an element
// ---------------------------------------------------------------------------

/// Box sides (top, right, bottom, left).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoxSides {
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
    pub left: Length,
}

impl Default for Length {
    fn default() -> Self {
        Length::Px(0.0)
    }
}

impl BoxSides {
    pub fn all(value: Length) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub fn from_pair(vertical: Length, horizontal: Length) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }

    pub fn from_quad(top: Length, right: Length, bottom: Length, left: Length) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }
}

/// Display mode.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Display {
    #[default]
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    None,
}

/// Position mode.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
}

/// Flex direction.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum FlexDirection {
    #[default]
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

/// Flex wrap.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum FlexWrap {
    #[default]
    NoWrap,
    Wrap,
    WrapReverse,
}

/// Justify content (flexbox).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum JustifyContent {
    #[default]
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// Align items (flexbox).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AlignItems {
    #[default]
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
}

/// Text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Right,
    Center,
    Justify,
}

/// A transition definition.
#[derive(Debug, Clone)]
pub struct Transition {
    pub property: String,
    pub duration: Time,
    pub timing_function: Easing,
    pub delay: Time,
}

/// A keyframe in a CSS animation.
#[derive(Debug, Clone)]
pub struct Keyframe {
    pub selector: String, // "from", "to", or "0%", "50%", "100%"
    pub declarations: Vec<Declaration>,
}

/// A CSS animation definition.
#[derive(Debug, Clone)]
pub struct Animation {
    pub name: String,
    pub duration: Time,
    pub timing_function: Easing,
    pub delay: Time,
    pub iteration_count: AnimationIterationCount,
    pub direction: AnimationDirection,
    pub fill_mode: AnimationFillMode,
    pub play_state: AnimationPlayState,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnimationIterationCount {
    Count(f32),
    Infinite,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AnimationDirection {
    #[default]
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AnimationFillMode {
    #[default]
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AnimationPlayState {
    #[default]
    Running,
    Paused,
}

/// The fully computed style for an element.
#[derive(Debug, Clone)]
pub struct ComputedStyle {
    // Display & box
    pub display: Display,
    pub position: Position,

    // Box model
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub min_height: Length,
    pub max_width: Length,
    pub max_height: Length,
    pub margin: BoxSides,
    pub padding: BoxSides,
    pub border_width: BoxSides,
    pub border_color: Color,
    pub border_style: String, // solid, dashed, dotted, none
    pub box_sizing: BoxSizing,

    // Colors & backgrounds
    pub color: Color,
    pub background_color: Color,
    pub background_image: Option<String>,
    pub background_size: BackgroundSize,
    pub background_position: String,
    pub background_repeat: String,

    // Text
    pub font_family: String,
    pub font_size: Length,
    pub font_weight: FontWeight,
    pub font_style: String, // normal, italic
    pub text_align: TextAlign,
    pub line_height: Length,
    pub text_decoration: String,
    pub white_space: String,
    pub text_transform: String,
    pub letter_spacing: Length,
    pub word_spacing: Length,

    // Flexbox
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_content: AlignItems,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Length,
    pub order: i32,
    pub align_self: Option<AlignItems>,

    // Grid
    pub grid_template_columns: String,
    pub grid_template_rows: String,
    pub grid_gap: Length,
    pub grid_column_gap: Length,
    pub grid_column: String,
    pub grid_row: String,

    // Visibility
    pub visibility: Visibility,
    pub opacity: f32,
    pub overflow: Overflow,

    // Transforms
    pub transform: Transform,
    pub transform_origin: String,

    // Transitions & animations
    pub transitions: Vec<Transition>,
    pub animations: Vec<Animation>,

    // Misc
    pub cursor: String,
    pub z_index: i32,
    pub float: String,
    pub clear: String,
    pub vertical_align: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BoxSizing {
    #[default]
    ContentBox,
    BorderBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BackgroundSize {
    #[default]
    Auto,
    Cover,
    Contain,
    Lengths(Length, Length),
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Visibility {
    #[default]
    Visible,
    Hidden,
    Collapse,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Overflow {
    #[default]
    Visible,
    Hidden,
    Scroll,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[derive(Default)]
pub enum FontWeight {
    #[default]
    Normal,
    Bold,
    Bolder,
    Lighter,
    W100,
    W200,
    W300,
    W400,
    W500,
    W600,
    W700,
    W800,
    W900,
}


impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Block,
            position: Position::Static,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            min_height: Length::Auto,
            max_width: Length::None,
            max_height: Length::None,
            margin: BoxSides::all(Length::Px(0.0)),
            padding: BoxSides::all(Length::Px(0.0)),
            border_width: BoxSides::all(Length::Px(0.0)),
            border_color: Color::BLACK,
            border_style: "none".to_string(),
            box_sizing: BoxSizing::ContentBox,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background_image: None,
            background_size: BackgroundSize::Auto,
            background_position: "0% 0%".to_string(),
            background_repeat: "repeat".to_string(),
            font_family: "sans-serif".to_string(),
            font_size: Length::Px(16.0),
            font_weight: FontWeight::Normal,
            font_style: "normal".to_string(),
            text_align: TextAlign::Left,
            line_height: Length::Px(0.0), // 0 means "normal"
            text_decoration: "none".to_string(),
            white_space: "normal".to_string(),
            text_transform: "none".to_string(),
            letter_spacing: Length::Px(0.0),
            word_spacing: Length::Px(0.0),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            align_content: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Length::Auto,
            order: 0,
            align_self: None,
            grid_template_columns: "none".to_string(),
            grid_template_rows: "none".to_string(),
            grid_gap: Length::Px(0.0),
            grid_column_gap: Length::Px(0.0),
            grid_column: "auto".to_string(),
            grid_row: "auto".to_string(),
            visibility: Visibility::Visible,
            opacity: 1.0,
            overflow: Overflow::Visible,
            transform: Transform::None,
            transform_origin: "50% 50%".to_string(),
            transitions: Vec::new(),
            animations: Vec::new(),
            cursor: "default".to_string(),
            z_index: 0,
            float: "none".to_string(),
            clear: "none".to_string(),
            vertical_align: "baseline".to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// Style computation: match selectors against DOM, compute styles
// ---------------------------------------------------------------------------

/// Compute the style for an element by matching all stylesheet rules.
/// `parent_style` provides inherited properties and CSS variables.
/// `root_font_size` resolves `rem` values; em/% font sizes resolve against
/// the parent's font size at compute time.
/// `overrides` maps element pointer → per-element property overrides applied
/// with the highest priority (used by animations and transitions).
#[allow(clippy::too_many_arguments)] // threading layout state through the cascade
pub fn compute_style(
    element: &Handle,
    stylesheets: &[StyleSheet],
    parent_style: Option<&ComputedStyle>,
    parent_vars: &CssVariables,
    element_index: usize,
    siblings: &[Handle],
    root_font_size: f32,
    overrides: &HashMap<usize, Vec<(String, String)>>,
) -> (ComputedStyle, CssVariables) {
    let mut style = ComputedStyle::default();
    let mut variables = CssVariables::new();

    // Inherit from parent
    if let Some(ps) = parent_style {
        inherit_style(&mut style, ps);
        variables.inherit_from(parent_vars);
    }

    // The parent's resolved font size, used to resolve em/% font sizes.
    let parent_font_px = parent_style
        .map(|ps| {
            ps.font_size
                .to_px(root_font_size, root_font_size, 0.0, 0.0, 0.0)
        })
        .unwrap_or(root_font_size);

    // Collect matching rules with their specificity
    let mut matched: Vec<(u32, &StyleRule)> = Vec::new();
    for sheet in stylesheets {
        for rule in &sheet.rules {
            for selector in &rule.selectors {
                if selector_matches(selector, element, siblings, element_index) {
                    let specificity = selector_specificity(selector);
                    matched.push((specificity, rule));
                    break; // Only count a rule once per element
                }
            }
        }
    }

    // Sort by specificity (lowest first, so highest specificity wins)
    matched.sort_by_key(|(spec, _)| *spec);

    // Apply declarations in order of specificity
    // Also collect CSS variables first (they need to be resolved before other values)
    let mut variable_decls: Vec<&Declaration> = Vec::new();
    let mut normal_decls: Vec<&Declaration> = Vec::new();

    for (_, rule) in &matched {
        for decl in &rule.declarations {
            if decl.property.starts_with("--") {
                variable_decls.push(decl);
            } else {
                normal_decls.push(decl);
            }
        }
    }

    // Apply CSS variables first
    for decl in variable_decls {
        variables.set(decl.property.clone(), declaration_to_string(&decl.value));
    }

    // Now apply normal declarations, resolving var() references
    for decl in normal_decls {
        apply_declaration(&mut style, decl, &variables, parent_font_px, root_font_size);
    }

    // Apply inline style attribute (highest priority)
    if let Some(inline_style) = html::get_attribute(element, "style") {
        let inline_sheet = StyleSheet::parse(&format!("x{{{}}}", inline_style));
        if let Some(rule) = inline_sheet.rules.first() {
            // Collect inline variables first
            for decl in &rule.declarations {
                if decl.property.starts_with("--") {
                    variables.set(decl.property.clone(), declaration_to_string(&decl.value));
                }
            }
            for decl in &rule.declarations {
                if !decl.property.starts_with("--") {
                    apply_declaration(&mut style, decl, &variables, parent_font_px, root_font_size);
                }
            }
        }
    }

    // Apply per-element overrides (animations, transitions) — highest priority.
    let element_key = Rc::as_ptr(element) as usize;
    if let Some(props) = overrides.get(&element_key) {
        for (property, value) in props {
            let decl = Declaration {
                property: property.to_lowercase(),
                value: parser::parse_declaration_value(value),
                important: false,
            };
            if !decl.property.starts_with("--") {
                apply_declaration(&mut style, &decl, &variables, parent_font_px, root_font_size);
            }
        }
    }

    (style, variables)
}

fn inherit_style(child: &mut ComputedStyle, parent: &ComputedStyle) {
    // Inherited properties
    child.color = parent.color;
    child.font_family = parent.font_family.clone();
    child.font_size = parent.font_size;
    child.font_weight = parent.font_weight;
    child.font_style = parent.font_style.clone();
    child.text_align = parent.text_align;
    child.line_height = parent.line_height;
    child.visibility = parent.visibility;
    child.letter_spacing = parent.letter_spacing;
    child.word_spacing = parent.word_spacing;
    child.text_transform = parent.text_transform.clone();
    child.white_space = parent.white_space.clone();
}

pub fn declaration_to_string(value: &DeclarationValue) -> String {
    match value {
        DeclarationValue::Color(c) => format!("rgba({},{},{},{})", c.r, c.g, c.b, c.a),
        DeclarationValue::Length(l) => l.to_string(),
        DeclarationValue::LengthPair(a, b) => format!("{} {}", a, b),
        DeclarationValue::LengthQuad(a, b, c, d) => format!("{} {} {} {}", a, b, c, d),
        DeclarationValue::String(s) => s.clone(),
        DeclarationValue::Number(n) => n.to_string(),
        DeclarationValue::Integer(n) => n.to_string(),
        DeclarationValue::Bool(b) => b.to_string(),
        DeclarationValue::Identify(s) => s.clone(),
        DeclarationValue::List(items) => items
            .iter()
            .map(declaration_to_string)
            .collect::<Vec<_>>()
            .join(" "),
        DeclarationValue::Transform(t) => format!("{:?}", t),
        DeclarationValue::Time(t) => format!("{}ms", t.to_ms()),
        DeclarationValue::Easing(e) => format!("{:?}", e),
        DeclarationValue::Variable(v) => format!("var({})", v),
        DeclarationValue::Raw(s) => s.clone(),
    }
}

fn apply_declaration(
    style: &mut ComputedStyle,
    decl: &Declaration,
    vars: &CssVariables,
    parent_font_px: f32,
    root_font_size: f32,
) {
    let value = &decl.value;

    // Resolve CSS variable references
    let resolved;
    let value = if let DeclarationValue::Variable(var_ref) = value {
        if let Some(resolved_str) = vars.resolve(var_ref) {
            resolved = parse_declaration_value_from_str(&resolved_str);
            &resolved
        } else {
            return; // Variable not found, skip
        }
    } else {
        value
    };

    match decl.property.as_str() {
        // Display & position
        "display" => {
            style.display = parse_display(value);
        }
        "position" => {
            style.position = parse_position(value);
        }

        // Box model
        "width" => style.width = value.as_length().unwrap_or(Length::Auto),
        "height" => style.height = value.as_length().unwrap_or(Length::Auto),
        "min-width" => style.min_width = value.as_length().unwrap_or(Length::Auto),
        "min-height" => style.min_height = value.as_length().unwrap_or(Length::Auto),
        "max-width" => style.max_width = value.as_length().unwrap_or(Length::None),
        "max-height" => style.max_height = value.as_length().unwrap_or(Length::None),
        "margin" => style.margin = parse_box_sides(value),
        "margin-top" => style.margin.top = value.as_length().unwrap_or(Length::Px(0.0)),
        "margin-right" => style.margin.right = value.as_length().unwrap_or(Length::Px(0.0)),
        "margin-bottom" => style.margin.bottom = value.as_length().unwrap_or(Length::Px(0.0)),
        "margin-left" => style.margin.left = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding" => style.padding = parse_box_sides(value),
        "padding-top" => style.padding.top = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-right" => style.padding.right = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-bottom" => style.padding.bottom = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-left" => style.padding.left = value.as_length().unwrap_or(Length::Px(0.0)),
        "border-width" => style.border_width = parse_box_sides(value),
        "border-top-width" => {
            style.border_width.top = value.as_length().unwrap_or(Length::Px(0.0))
        }
        "border-right-width" => {
            style.border_width.right = value.as_length().unwrap_or(Length::Px(0.0))
        }
        "border-bottom-width" => {
            style.border_width.bottom = value.as_length().unwrap_or(Length::Px(0.0))
        }
        "border-left-width" => {
            style.border_width.left = value.as_length().unwrap_or(Length::Px(0.0))
        }
        "border-color" => {
            style.border_color = value.as_color().unwrap_or(Color::BLACK)
        }
        "border" => {
            // Shorthand: border: width style color
            if let DeclarationValue::List(items) = value {
                for item in items {
                    if let Some(c) = item.as_color() {
                        style.border_color = c;
                    } else if let Some(l) = item.as_length() {
                        style.border_width = BoxSides::all(l);
                    } else if let Some(s) = item.as_string() {
                        style.border_style = s.to_string();
                    }
                }
            }
        }
        "box-sizing" => {
            style.box_sizing = match value.as_string() {
                Some("border-box") => BoxSizing::BorderBox,
                _ => BoxSizing::ContentBox,
            }
        }

        // Colors & backgrounds
        "color" => {
            if let Some(c) = value.as_color() {
                style.color = c;
            }
        }
        "background" | "background-color" => {
            if let Some(c) = value.as_color() {
                style.background_color = c;
            } else if let Some(s) = value.as_string() {
                // Could be a color name or url()
                if let Some(c) = Color::parse(s) {
                    style.background_color = c;
                }
            }
        }
        "background-image" => {
            if let Some(s) = value.as_string() {
                style.background_image = Some(s.to_string());
            }
        }

        // Text
        "font-family" => {
            if let Some(s) = value.as_string() {
                style.font_family = s.to_string();
            }
        }
        "font-size" => {
            if let Some(l) = value.as_length() {
                // Resolve em / rem / percent font sizes now so that
                // inheritance cascades against the right base size.
                style.font_size = match l {
                    Length::Em(v) => Length::Px(parent_font_px * v),
                    Length::Rem(v) => Length::Px(root_font_size * v),
                    Length::Percent(v) => Length::Px(parent_font_px * v / 100.0),
                    other => other,
                };
            }
        }
        "font-weight" => {
            style.font_weight = parse_font_weight(value);
        }
        "font-style" => {
            if let Some(s) = value.as_string() {
                style.font_style = s.to_string();
            }
        }
        "text-align" => {
            style.text_align = match value.as_string() {
                Some("left") => TextAlign::Left,
                Some("right") => TextAlign::Right,
                Some("center") => TextAlign::Center,
                Some("justify") => TextAlign::Justify,
                _ => TextAlign::Left,
            }
        }
        "line-height" => {
            if let Some(l) = value.as_length() {
                style.line_height = l;
            } else if let Some(n) = value.as_number() {
                // Unitless line-height is a multiplier
                style.line_height = Length::Em(n);
            }
        }
        "text-decoration" => {
            if let Some(s) = value.as_string() {
                style.text_decoration = s.to_string();
            }
        }
        "letter-spacing" => {
            if let Some(l) = value.as_length() {
                style.letter_spacing = l;
            }
        }
        "word-spacing" => {
            if let Some(l) = value.as_length() {
                style.word_spacing = l;
            }
        }
        "text-transform" => {
            if let Some(s) = value.as_string() {
                style.text_transform = s.to_string();
            }
        }
        "white-space" => {
            if let Some(s) = value.as_string() {
                style.white_space = s.to_string();
            }
        }

        // Flexbox
        "flex-direction" => {
            style.flex_direction = match value.as_string() {
                Some("row") => FlexDirection::Row,
                Some("row-reverse") => FlexDirection::RowReverse,
                Some("column") => FlexDirection::Column,
                Some("column-reverse") => FlexDirection::ColumnReverse,
                _ => FlexDirection::Row,
            }
        }
        "flex-wrap" => {
            style.flex_wrap = match value.as_string() {
                Some("wrap") => FlexWrap::Wrap,
                Some("wrap-reverse") => FlexWrap::WrapReverse,
                _ => FlexWrap::NoWrap,
            }
        }
        "justify-content" => {
            style.justify_content = match value.as_string() {
                Some("flex-start") => JustifyContent::FlexStart,
                Some("flex-end") => JustifyContent::FlexEnd,
                Some("center") => JustifyContent::Center,
                Some("space-between") => JustifyContent::SpaceBetween,
                Some("space-around") => JustifyContent::SpaceAround,
                Some("space-evenly") => JustifyContent::SpaceEvenly,
                _ => JustifyContent::FlexStart,
            }
        }
        "align-items" => {
            style.align_items = parse_align_items(value);
        }
        "align-content" => {
            style.align_content = parse_align_items(value);
        }
        "align-self" => {
            style.align_self = Some(parse_align_items(value));
        }
        "flex-grow" => {
            if let Some(n) = value.as_number() {
                style.flex_grow = n;
            }
        }
        "flex-shrink" => {
            if let Some(n) = value.as_number() {
                style.flex_shrink = n;
            }
        }
        "flex-basis" => {
            if let Some(l) = value.as_length() {
                style.flex_basis = l;
            }
        }
        "flex" => {
            // Shorthand: flex: grow shrink basis
            if let DeclarationValue::List(items) = value {
                if let Some(n) = items.first().and_then(|v| v.as_number()) {
                    style.flex_grow = n;
                }
                if items.len() > 1 {
                    if let Some(n) = items.get(1).and_then(|v| v.as_number()) {
                        style.flex_shrink = n;
                    }
                    if let Some(l) = items.get(2).and_then(|v| v.as_length()) {
                        style.flex_basis = l;
                    }
                }
            } else if let Some(n) = value.as_number() {
                style.flex_grow = n;
                style.flex_shrink = 1.0;
                style.flex_basis = Length::Px(0.0);
            }
        }
        "order" => {
            if let Some(n) = value.as_number() {
                style.order = n as i32;
            }
        }

        // Grid
        "grid-template-columns" => {
            if let Some(s) = value.as_string() {
                style.grid_template_columns = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_template_columns = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        "grid-template-rows" => {
            if let Some(s) = value.as_string() {
                style.grid_template_rows = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_template_rows = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        "grid-gap" | "gap" | "row-gap" => {
            if let Some(l) = value.as_length() {
                style.grid_gap = l;
                if decl.property == "gap" {
                    style.grid_column_gap = l;
                }
            } else if let DeclarationValue::LengthPair(row, col) = value {
                style.grid_gap = *row;
                style.grid_column_gap = *col;
            }
        }
        "column-gap" | "grid-column-gap" => {
            if let Some(l) = value.as_length() {
                style.grid_column_gap = l;
            }
        }
        "grid-column" => {
            if let Some(s) = value.as_string() {
                style.grid_column = s.to_string();
            }
        }
        "grid-row" => {
            if let Some(s) = value.as_string() {
                style.grid_row = s.to_string();
            }
        }

        // Visibility
        "visibility" => {
            style.visibility = match value.as_string() {
                Some("hidden") => Visibility::Hidden,
                Some("collapse") => Visibility::Collapse,
                _ => Visibility::Visible,
            }
        }
        "opacity" => {
            if let Some(n) = value.as_number() {
                style.opacity = n.clamp(0.0, 1.0);
            }
        }
        "overflow" => {
            style.overflow = match keyword(value).as_deref() {
                Some("hidden") => Overflow::Hidden,
                Some("scroll") => Overflow::Scroll,
                Some("auto") => Overflow::Auto,
                _ => Overflow::Visible,
            }
        }

        // Transforms
        "transform" => {
            if let DeclarationValue::Transform(t) = value {
                style.transform = t.clone();
            } else if let Some(s) = value.as_string() {
                if let Some(t) = Transform::parse(s) {
                    style.transform = t;
                }
            }
        }
        "transform-origin" => {
            if let Some(s) = value.as_string() {
                style.transform_origin = s.to_string();
            }
        }

        // Misc
        "cursor" => {
            if let Some(k) = keyword(value) {
                style.cursor = k;
            }
        }
        "z-index" => {
            if let Some(n) = value.as_number() {
                style.z_index = n as i32;
            }
        }
        "float" => {
            if let Some(s) = value.as_string() {
                style.float = s.to_string();
            }
        }
        "clear" => {
            if let Some(s) = value.as_string() {
                style.clear = s.to_string();
            }
        }
        "vertical-align" => {
            if let Some(s) = value.as_string() {
                style.vertical_align = s.to_string();
            }
        }

        // Transitions
        "transition" => {
            style.transitions = parse_transition(value);
        }
        "transition-property" => {
            // Merged into transition shorthand handling
        }
        "transition-duration" => {
            // Merged into transition shorthand handling
        }
        "transition-timing-function" => {
            // Merged into transition shorthand handling
        }
        "transition-delay" => {
            // Merged into transition shorthand handling
        }

        // Animations
        "animation" => {
            style.animations = parse_animation(value);
        }
        "animation-name" => {
            // Merged into animation shorthand
        }
        "animation-duration" => {
            // Merged into animation shorthand
        }
        "animation-timing-function" => {
            // Merged into animation shorthand
        }
        "animation-delay" => {
            // Merged into animation shorthand
        }
        "animation-iteration-count" => {
            // Merged into animation shorthand
        }
        "animation-direction" => {
            // Merged into animation shorthand
        }
        "animation-fill-mode" => {
            // Merged into animation shorthand
        }
        "animation-play-state" => {
            // Merged into animation shorthand
        }

        _ => {
            // Unknown property — ignore
        }
    }
}

fn parse_declaration_value_from_str(s: &str) -> DeclarationValue {
    // Re-use the parser's value parsing
    parser::parse_declaration_value(s)
}

/// Extract a keyword from a declaration value. Bare `none`/`auto` keywords
/// are claimed by the length parser (they are valid lengths for width &
/// friends), so they are unwrapped here for keyword properties such as
/// `display: none` and `overflow: auto`.
fn keyword(value: &DeclarationValue) -> Option<String> {
    match value {
        DeclarationValue::String(s) | DeclarationValue::Identify(s) | DeclarationValue::Raw(s) => {
            Some(s.clone())
        }
        DeclarationValue::Length(Length::None) => Some("none".to_string()),
        DeclarationValue::Length(Length::Auto) => Some("auto".to_string()),
        DeclarationValue::List(items) if items.len() == 1 => keyword(&items[0]),
        _ => None,
    }
}

fn parse_display(value: &DeclarationValue) -> Display {
    match keyword(value).as_deref() {
        Some("block") => Display::Block,
        Some("inline") => Display::Inline,
        Some("inline-block") => Display::InlineBlock,
        Some("flex") => Display::Flex,
        Some("inline-flex") => Display::InlineFlex,
        Some("grid") => Display::Grid,
        Some("inline-grid") => Display::InlineGrid,
        Some("none") => Display::None,
        _ => Display::Block,
    }
}

fn parse_position(value: &DeclarationValue) -> Position {
    match keyword(value).as_deref() {
        Some("relative") => Position::Relative,
        Some("absolute") => Position::Absolute,
        Some("fixed") => Position::Fixed,
        _ => Position::Static,
    }
}

fn parse_box_sides(value: &DeclarationValue) -> BoxSides {
    match value {
        DeclarationValue::Length(l) => BoxSides::all(*l),
        DeclarationValue::LengthPair(a, b) => BoxSides::from_pair(*a, *b),
        DeclarationValue::LengthQuad(t, r, b, l) => BoxSides::from_quad(*t, *r, *b, *l),
        DeclarationValue::List(items) => {
            let lengths: Vec<Length> = items
                .iter()
                .filter_map(|v| v.as_length())
                .collect();
            match lengths.len() {
                1 => BoxSides::all(lengths[0]),
                2 => BoxSides::from_pair(lengths[0], lengths[1]),
                4 => BoxSides::from_quad(lengths[0], lengths[1], lengths[2], lengths[3]),
                _ => BoxSides::all(Length::Px(0.0)),
            }
        }
        _ => BoxSides::all(Length::Px(0.0)),
    }
}

fn parse_font_weight(value: &DeclarationValue) -> FontWeight {
    match value.as_string() {
        Some("normal") => FontWeight::Normal,
        Some("bold") => FontWeight::Bold,
        Some("bolder") => FontWeight::Bolder,
        Some("lighter") => FontWeight::Lighter,
        _ => {
            if let Some(n) = value.as_number() {
                match n as i32 {
                    100 => FontWeight::W100,
                    200 => FontWeight::W200,
                    300 => FontWeight::W300,
                    400 => FontWeight::W400,
                    500 => FontWeight::W500,
                    600 => FontWeight::W600,
                    700 => FontWeight::W700,
                    800 => FontWeight::W800,
                    900 => FontWeight::W900,
                    _ => FontWeight::Normal,
                }
            } else {
                FontWeight::Normal
            }
        }
    }
}

fn parse_align_items(value: &DeclarationValue) -> AlignItems {
    match value.as_string() {
        Some("flex-start") => AlignItems::FlexStart,
        Some("flex-end") => AlignItems::FlexEnd,
        Some("center") => AlignItems::Center,
        Some("baseline") => AlignItems::Baseline,
        Some("stretch") => AlignItems::Stretch,
        _ => AlignItems::Stretch,
    }
}

/// Convert a declaration value back to a CSS string. Lists (as produced by
/// the value parser for space-separated shorthands like `animation: pulse
/// 1.5s infinite`) are joined so shorthand parsers can work on the string
/// form.
fn value_as_css_string(value: &DeclarationValue) -> Option<String> {
    match value {
        DeclarationValue::List(items) => Some(
            items
                .iter()
                .map(declaration_to_string)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        v => v.as_string().map(str::to_string),
    }
}

fn parse_transition(value: &DeclarationValue) -> Vec<Transition> {
    // Parse transition shorthand: "property duration timing-function delay",
    // possibly comma-separated for multiple transitions.
    let Some(s) = value_as_css_string(value) else {
        return Vec::new();
    };

    let mut transitions = Vec::new();
    for part in parser::split_top_level(&s, ',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        transitions.push(parse_single_transition(part));
    }
    transitions
}

fn parse_single_transition(s: &str) -> Transition {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let mut prop = "all".to_string();
    let mut duration = Time(0.0, values::TimeUnit::Ms);
    let mut timing = Easing::Ease;
    let mut delay = Time(0.0, values::TimeUnit::Ms);
    let mut time_count = 0;

    for part in parts {
        if let Some(t) = Time::parse(part) {
            if time_count == 0 {
                duration = t;
            } else {
                delay = t;
            }
            time_count += 1;
        } else if let Some(e) = Easing::parse(part) {
            timing = e;
        } else {
            prop = part.to_string();
        }
    }

    Transition {
        property: prop,
        duration,
        timing_function: timing,
        delay,
    }
}

fn parse_animation(value: &DeclarationValue) -> Vec<Animation> {
    // Parse animation shorthand:
    // "name duration timing-function delay iteration-count direction fill-mode play-state",
    // possibly comma-separated for multiple animations.
    let Some(s) = value_as_css_string(value) else {
        return Vec::new();
    };

    let mut animations = Vec::new();
    for part in parser::split_top_level(&s, ',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(animation) = parse_single_animation(part) {
            animations.push(animation);
        }
    }
    animations
}

fn parse_single_animation(s: &str) -> Option<Animation> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let mut name = String::new();
    let mut duration = Time(0.0, values::TimeUnit::Ms);
    let mut timing = Easing::Ease;
    let mut delay = Time(0.0, values::TimeUnit::Ms);
    let mut iteration = AnimationIterationCount::Count(1.0);
    let mut direction = AnimationDirection::Normal;
    let mut fill_mode = AnimationFillMode::None;
    let mut play_state = AnimationPlayState::Running;
    let mut time_count = 0;

    for part in parts {
        let lower = part.to_lowercase();
        if let Some(t) = Time::parse(part) {
            if time_count == 0 {
                duration = t;
            } else {
                delay = t;
            }
            time_count += 1;
        } else if let Some(e) = Easing::parse(part) {
            timing = e;
        } else if lower == "infinite" {
            iteration = AnimationIterationCount::Infinite;
        } else if let Ok(n) = lower.parse::<f32>() {
            iteration = AnimationIterationCount::Count(n);
        } else if lower == "reverse" {
            direction = AnimationDirection::Reverse;
        } else if lower == "alternate" {
            direction = AnimationDirection::Alternate;
        } else if lower == "alternate-reverse" {
            direction = AnimationDirection::AlternateReverse;
        } else if lower == "forwards" {
            fill_mode = AnimationFillMode::Forwards;
        } else if lower == "backwards" {
            fill_mode = AnimationFillMode::Backwards;
        } else if lower == "both" {
            fill_mode = AnimationFillMode::Both;
        } else if lower == "paused" {
            play_state = AnimationPlayState::Paused;
        } else if lower == "running" {
            play_state = AnimationPlayState::Running;
        } else if lower == "none" {
            // animation: none
            return None;
        } else {
            name = part.to_string();
        }
    }

    if name.is_empty() {
        return None;
    }
    Some(Animation {
        name,
        duration,
        timing_function: timing,
        delay,
        iteration_count: iteration,
        direction,
        fill_mode,
        play_state,
    })
}

// ---------------------------------------------------------------------------
// Selector matching
// ---------------------------------------------------------------------------

fn selector_matches(
    selector: &Selector,
    element: &Handle,
    siblings: &[Handle],
    element_index: usize,
) -> bool {
    match selector {
        Selector::Compound(simples) => simples
            .iter()
            .all(|s| simple_selector_matches(s, element, siblings, element_index)),
        Selector::Universal => true,
        Selector::Type(tag) => html::tag_name(element).as_deref() == Some(tag.as_str()),
        Selector::Class(class) => html::has_class(element, class),
        Selector::Id(id) => html::get_id(element).as_deref() == Some(id.as_str()),
        Selector::Descendant(ancestor, target) => {
            // Check if target matches element and some ancestor matches ancestor
            if !selector_matches(target, element, siblings, element_index) {
                return false;
            }
            // Walk up the tree looking for ancestor match
            let mut current = element_parent(element);
            while let Some(parent) = current {
                if selector_matches(ancestor, &parent, &[], 0) {
                    return true;
                }
                current = element_parent(&parent);
            }
            false
        }
        Selector::Child(parent_sel, target) => {
            if !selector_matches(target, element, siblings, element_index) {
                return false;
            }
            if let Some(parent) = element_parent(element) {
                selector_matches(parent_sel, &parent, &[], 0)
            } else {
                false
            }
        }
        Selector::AdjacentSibling(prev_sel, target) => {
            if !selector_matches(target, element, siblings, element_index) {
                return false;
            }
            if element_index > 0 {
                selector_matches(prev_sel, &siblings[element_index - 1], &[], 0)
            } else {
                false
            }
        }
        Selector::GeneralSibling(prev_sel, target) => {
            if !selector_matches(target, element, siblings, element_index) {
                return false;
            }
            for sibling in siblings.iter().take(element_index) {
                if selector_matches(prev_sel, sibling, &[], 0) {
                    return true;
                }
            }
            false
        }
        Selector::FirstChild(inner) => {
            element_index == 0 && selector_matches(inner, element, siblings, element_index)
        }
        Selector::LastChild(inner) => {
            element_index + 1 == siblings.len()
                && selector_matches(inner, element, siblings, element_index)
        }
        Selector::NthChild(inner, nth) => {
            nth.matches(element_index) && selector_matches(inner, element, siblings, element_index)
        }
        Selector::Not(inner, target) => {
            selector_matches(target, element, siblings, element_index)
                && !selector_matches(inner, element, siblings, element_index)
        }
        Selector::PseudoClass(inner, _pseudo) => {
            // Pseudo-classes like :hover require state — always match for now
            selector_matches(inner, element, siblings, element_index)
        }
        _ => {
            // Attribute selectors and others handled in compound
            false
        }
    }
}

fn simple_selector_matches(
    selector: &SimpleSelector,
    element: &Handle,
    siblings: &[Handle],
    element_index: usize,
) -> bool {
    match selector {
        SimpleSelector::Universal => true,
        SimpleSelector::Type(tag) => html::tag_name(element).as_deref() == Some(tag.as_str()),
        SimpleSelector::Class(class) => html::has_class(element, class),
        SimpleSelector::Id(id) => html::get_id(element).as_deref() == Some(id.as_str()),
        SimpleSelector::AttributePresent(name) => html::get_attribute(element, name).is_some(),
        SimpleSelector::AttributeEquals(name, value) => {
            html::get_attribute(element, name).as_deref() == Some(value.as_str())
        }
        SimpleSelector::AttributeIncludes(name, value) => {
            html::get_attribute(element, name)
                .map(|v| v.split_whitespace().any(|w| w == value))
                .unwrap_or(false)
        }
        SimpleSelector::AttributeStartsWith(name, value) => {
            html::get_attribute(element, name)
                .map(|v| v.starts_with(value))
                .unwrap_or(false)
        }
        SimpleSelector::AttributeEndsWith(name, value) => {
            html::get_attribute(element, name)
                .map(|v| v.ends_with(value))
                .unwrap_or(false)
        }
        SimpleSelector::AttributeSubstring(name, value) => {
            html::get_attribute(element, name)
                .map(|v| v.contains(value))
                .unwrap_or(false)
        }
        SimpleSelector::AttributeDashEquals(name, value) => {
            // [attr|=value]: exact match or a value- prefix (e.g. lang="en-US")
            html::get_attribute(element, name)
                .map(|v| v == *value || v.starts_with(&format!("{}-", value)))
                .unwrap_or(false)
        }
        SimpleSelector::FirstChild => element_index == 0,
        SimpleSelector::LastChild => element_index + 1 == siblings.len(),
        SimpleSelector::NthChild(nth) => nth.matches(element_index),
        SimpleSelector::Not(inner) => !simple_selector_matches(inner, element, siblings, element_index),
        SimpleSelector::PseudoClass(_) => true, // State-based, always match for now
    }
}

fn element_parent(element: &Handle) -> Option<Handle> {
    // Read the parent Cell safely: take the value out, then put it back.
    // The parent is set once during parsing and never changes afterwards.
    let parent = element.parent.take();
    let result = parent.as_ref().and_then(|w| w.upgrade());
    element.parent.set(parent);
    result
}

/// Check whether an element matches a selector string like `#id`, `.class`,
/// `tag`, or a compound/complex selector. Used by the IPC command handler
/// and the event system.
pub fn matches_selector(
    element: &Handle,
    selector_str: &str,
    siblings: &[Handle],
    element_index: usize,
) -> bool {
    let selectors = parser::parse_selector_list_str(selector_str);
    selectors
        .iter()
        .any(|s| selector_matches(s, element, siblings, element_index))
}

/// Find the first element (depth-first) matching a selector string.
pub fn find_first_match(document: &Handle, selector_str: &str) -> Option<Handle> {
    let mut found: Option<Handle> = None;
    fn walk(
        handle: &Handle,
        selector_str: &str,
        found: &mut Option<Handle>,
    ) {
        if found.is_some() {
            return;
        }
        let children = html::children(handle);
        let element_children: Vec<Handle> = children
            .iter()
            .filter(|h| html::is_element(h))
            .cloned()
            .collect();
        for (index, child) in element_children.iter().enumerate() {
            if matches_selector(child, selector_str, &element_children, index) {
                *found = Some(child.clone());
                return;
            }
            walk(child, selector_str, found);
            if found.is_some() {
                return;
            }
        }
    }
    walk(document, selector_str, &mut found);
    found
}

/// Find all elements matching a selector string, in document order.
pub fn find_all_matches(document: &Handle, selector_str: &str) -> Vec<Handle> {
    let mut found: Vec<Handle> = Vec::new();
    fn walk(handle: &Handle, selector_str: &str, found: &mut Vec<Handle>) {
        let children = html::children(handle);
        let element_children: Vec<Handle> = children
            .iter()
            .filter(|h| html::is_element(h))
            .cloned()
            .collect();
        for (index, child) in element_children.iter().enumerate() {
            if matches_selector(child, selector_str, &element_children, index) {
                found.push(child.clone());
            }
            walk(child, selector_str, found);
        }
    }
    walk(document, selector_str, &mut found);
    found
}

/// Calculate selector specificity as a 32-bit integer.
/// Format: (essential, IDs, classes/attributes/pseudo-classes, types/pseudo-elements)
/// We pack: essential << 24 | ids << 16 | classes << 8 | types
fn selector_specificity(selector: &Selector) -> u32 {
    match selector {
        Selector::Compound(simples) => simples.iter().map(simple_specificity).sum(),
        Selector::Universal => 0,
        Selector::Type(_) => 1,
        Selector::Class(_) => 1 << 8,
        Selector::Id(_) => 1 << 16,
        Selector::Descendant(a, b) | Selector::Child(a, b) => {
            selector_specificity(a) + selector_specificity(b)
        }
        Selector::AdjacentSibling(a, b) | Selector::GeneralSibling(a, b) => {
            selector_specificity(a) + selector_specificity(b)
        }
        Selector::FirstChild(inner)
        | Selector::LastChild(inner)
        | Selector::NthChild(inner, _)
        | Selector::Not(inner, _)
        | Selector::PseudoClass(inner, _) => selector_specificity(inner) + (1 << 8),
        _ => 0,
    }
}

fn simple_specificity(selector: &SimpleSelector) -> u32 {
    match selector {
        SimpleSelector::Universal => 0,
        SimpleSelector::Type(_) => 1,
        SimpleSelector::Class(_) => 1 << 8,
        SimpleSelector::Id(_) => 1 << 16,
        SimpleSelector::AttributePresent(_)
        | SimpleSelector::AttributeEquals(_, _)
        | SimpleSelector::AttributeIncludes(_, _)
        | SimpleSelector::AttributeStartsWith(_, _)
        | SimpleSelector::AttributeEndsWith(_, _)
        | SimpleSelector::AttributeSubstring(_, _)
        | SimpleSelector::AttributeDashEquals(_, _) => 1 << 8,
        SimpleSelector::FirstChild
        | SimpleSelector::LastChild
        | SimpleSelector::NthChild(_)
        | SimpleSelector::PseudoClass(_) => 1 << 8,
        SimpleSelector::Not(inner) => simple_specificity(inner),
    }
}

// ---------------------------------------------------------------------------
// Computed style serialization (IPC get-style, transition capture)
// ---------------------------------------------------------------------------

/// Serialize a single computed style property to its CSS string form.
/// Returns `None` for unknown property names.
pub fn style_property_value(style: &ComputedStyle, property: &str) -> Option<String> {
    let out = match property {
        "display" => format!("{:?}", style.display).to_lowercase(),
        "position" => format!("{:?}", style.position).to_lowercase(),
        "width" => style.width.to_string(),
        "height" => style.height.to_string(),
        "min-width" => style.min_width.to_string(),
        "min-height" => style.min_height.to_string(),
        "max-width" => style.max_width.to_string(),
        "max-height" => style.max_height.to_string(),
        "margin" => format_box_sides_str(&style.margin),
        "padding" => format_box_sides_str(&style.padding),
        "border-width" => format_box_sides_str(&style.border_width),
        "border-color" => color_to_string(style.border_color),
        "border-style" => style.border_style.clone(),
        "box-sizing" => match style.box_sizing {
            BoxSizing::ContentBox => "content-box".to_string(),
            BoxSizing::BorderBox => "border-box".to_string(),
        },
        "color" => color_to_string(style.color),
        "background-color" => color_to_string(style.background_color),
        "background-image" => style.background_image.clone()?,
        "font-family" => style.font_family.clone(),
        "font-size" => style.font_size.to_string(),
        "font-weight" => font_weight_to_string(style.font_weight),
        "font-style" => style.font_style.clone(),
        "text-align" => format!("{:?}", style.text_align).to_lowercase(),
        "line-height" => style.line_height.to_string(),
        "letter-spacing" => style.letter_spacing.to_string(),
        "word-spacing" => style.word_spacing.to_string(),
        "text-decoration" => style.text_decoration.clone(),
        "white-space" => style.white_space.clone(),
        "text-transform" => style.text_transform.clone(),
        "flex-direction" => format!("{:?}", style.flex_direction).to_lowercase(),
        "flex-wrap" => format!("{:?}", style.flex_wrap).to_lowercase(),
        "justify-content" => format!("{:?}", style.justify_content).to_lowercase(),
        "align-items" => format!("{:?}", style.align_items).to_lowercase(),
        "align-content" => format!("{:?}", style.align_content).to_lowercase(),
        "flex-grow" => style.flex_grow.to_string(),
        "flex-shrink" => style.flex_shrink.to_string(),
        "flex-basis" => style.flex_basis.to_string(),
        "order" => style.order.to_string(),
        "grid-template-columns" => style.grid_template_columns.clone(),
        "grid-template-rows" => style.grid_template_rows.clone(),
        "gap" | "row-gap" | "grid-gap" => style.grid_gap.to_string(),
        "column-gap" | "grid-column-gap" => style.grid_column_gap.to_string(),
        "visibility" => format!("{:?}", style.visibility).to_lowercase(),
        "opacity" => style.opacity.to_string(),
        "overflow" => format!("{:?}", style.overflow).to_lowercase(),
        "z-index" => style.z_index.to_string(),
        "cursor" => style.cursor.clone(),
        "float" => style.float.clone(),
        "clear" => style.clear.clone(),
        "vertical-align" => style.vertical_align.clone(),
        "transform-origin" => style.transform_origin.clone(),
        _ => return None,
    };
    Some(out)
}

/// Serialize the main computed style properties into a string map.
pub fn computed_style_to_map(style: &ComputedStyle) -> HashMap<String, String> {
    let properties = [
        "display",
        "position",
        "width",
        "height",
        "margin",
        "padding",
        "border-width",
        "border-color",
        "border-style",
        "box-sizing",
        "color",
        "background-color",
        "font-family",
        "font-size",
        "font-weight",
        "font-style",
        "text-align",
        "line-height",
        "flex-direction",
        "flex-wrap",
        "justify-content",
        "align-items",
        "flex-grow",
        "flex-shrink",
        "flex-basis",
        "order",
        "grid-template-columns",
        "grid-template-rows",
        "gap",
        "column-gap",
        "visibility",
        "opacity",
        "overflow",
        "z-index",
    ];
    let mut map = HashMap::new();
    for prop in properties {
        if let Some(value) = style_property_value(style, prop) {
            map.insert(prop.to_string(), value);
        }
    }
    map
}

fn format_box_sides_str(sides: &BoxSides) -> String {
    format!(
        "{} {} {} {}",
        sides.top, sides.right, sides.bottom, sides.left
    )
}

fn color_to_string(color: Color) -> String {
    if color.a >= 1.0 {
        format!("rgb({}, {}, {})", color.r, color.g, color.b)
    } else {
        format!("rgba({}, {}, {}, {:.3})", color.r, color.g, color.b, color.a)
    }
}

fn font_weight_to_string(weight: FontWeight) -> String {
    match weight {
        FontWeight::Normal => "normal".to_string(),
        FontWeight::Bold => "bold".to_string(),
        FontWeight::Bolder => "bolder".to_string(),
        FontWeight::Lighter => "lighter".to_string(),
        FontWeight::W100 => "100".to_string(),
        FontWeight::W200 => "200".to_string(),
        FontWeight::W300 => "300".to_string(),
        FontWeight::W400 => "400".to_string(),
        FontWeight::W500 => "500".to_string(),
        FontWeight::W600 => "600".to_string(),
        FontWeight::W700 => "700".to_string(),
        FontWeight::W800 => "800".to_string(),
        FontWeight::W900 => "900".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style_for(html: &str, css: &str) -> (ComputedStyle, markup5ever_rcdom::Handle) {
        let dom = crate::html::parse_html(html);
        let sheet = StyleSheet::parse(css);
        let body = crate::html::find_first_by_tag(&dom.document, "body").unwrap();
        let children: Vec<Handle> = crate::html::children(&body)
            .into_iter()
            .filter(crate::html::is_element)
            .collect();
        let target = children[0].clone();
        let overrides = HashMap::new();
        let (style, _) = compute_style(
            &target,
            std::slice::from_ref(&sheet),
            None,
            &CssVariables::new(),
            0,
            &children,
            16.0,
            &overrides,
        );
        (style, target)
    }

    #[test]
    fn text_align_default_is_left() {
        assert_eq!(TextAlign::default(), TextAlign::Left);
        let (style, _) = style_for("<body><p>x</p></body>", "");
        assert_eq!(style.text_align, TextAlign::Left);
    }

    #[test]
    fn css_variables_resolve_with_fallback() {
        let (style, _) = style_for(
            "<body><p>x</p></body>",
            ":root { --brand: #e94560; } p { color: var(--brand); }",
        );
        assert_eq!(style.color, Color::rgb(233, 69, 96));
    }

    #[test]
    fn css_variables_fallback_used_when_missing() {
        let (style, _) = style_for(
            "<body><p>x</p></body>",
            "p { color: var(--nope, lime); }",
        );
        assert_eq!(style.color, Color::rgb(0, 255, 0));
    }

    #[test]
    fn em_font_size_cascades_against_parent() {
        // parent 32px, child font-size 0.5em → 16px
        let dom = crate::html::parse_html(
            "<body><div id='a' style='font-size: 32px'><p id='b' style='font-size: 0.5em'>x</p></div></body>",
        );
        let sheet = StyleSheet::parse("");
        let body = crate::html::find_first_by_tag(&dom.document, "body").unwrap();
        let children: Vec<Handle> = crate::html::children(&body)
            .into_iter()
            .filter(crate::html::is_element)
            .collect();
        let overrides = HashMap::new();
        let (parent_style, parent_vars) = compute_style(
            &children[0],
            std::slice::from_ref(&sheet),
            None,
            &CssVariables::new(),
            0,
            &children,
            16.0,
            &overrides,
        );
        let grandkids: Vec<Handle> = crate::html::children(&children[0])
            .into_iter()
            .filter(crate::html::is_element)
            .collect();
        let (child_style, _) = compute_style(
            &grandkids[0],
            std::slice::from_ref(&sheet),
            Some(&parent_style),
            &parent_vars,
            0,
            &grandkids,
            16.0,
            &overrides,
        );
        assert_eq!(child_style.font_size, Length::Px(16.0));
    }

    #[test]
    fn rem_font_size_uses_root() {
        let (style, _) = style_for(
            "<body><p style='font-size: 2rem'>x</p></body>",
            "",
        );
        assert_eq!(style.font_size, Length::Px(32.0));
    }

    #[test]
    fn specificity_and_source_order() {
        // .cls (0,1,0) beats p (0,0,1); #id beats both; later same-specificity wins.
        let (style, _) = style_for(
            "<body><p class='c' id='i'>x</p></body>",
            "p { color: red; } .c { color: green; } p { color: blue; } #i { color: gold; }",
        );
        assert_eq!(style.color, Color::rgb(255, 215, 0));
    }

    #[test]
    fn inline_style_wins_over_stylesheet() {
        let (style, _) = style_for(
            "<body><p style='color: cyan'>x</p></body>",
            "p { color: red; }",
        );
        assert_eq!(style.color, Color::rgb(0, 255, 255));
    }

    #[test]
    fn per_element_overrides_win_over_everything() {
        let dom = crate::html::parse_html("<body><p>x</p></body>");
        let sheet = StyleSheet::parse("p { color: red; }");
        let body = crate::html::find_first_by_tag(&dom.document, "body").unwrap();
        let children: Vec<Handle> = crate::html::children(&body)
            .into_iter()
            .filter(crate::html::is_element)
            .collect();
        let mut overrides: HashMap<usize, Vec<(String, String)>> = HashMap::new();
        overrides.insert(
            std::rc::Rc::as_ptr(&children[0]) as usize,
            vec![("color".to_string(), "lime".to_string())],
        );
        let (style, _) = compute_style(
            &children[0],
            std::slice::from_ref(&sheet),
            None,
            &CssVariables::new(),
            0,
            &children,
            16.0,
            &overrides,
        );
        assert_eq!(style.color, Color::rgb(0, 255, 0));
    }

    #[test]
    fn animation_shorthand_parses_from_stylesheet() {
        // Regression: "animation: pulse 1.5s infinite alternate" arrives as a
        // value List and used to be silently dropped.
        let (style, _) = style_for(
            "<body><p>x</p></body>",
            "p { animation: pulse 1.5s ease-in-out infinite alternate; }",
        );
        assert_eq!(style.animations.len(), 1);
        let anim = &style.animations[0];
        assert_eq!(anim.name, "pulse");
        assert!((anim.duration.to_ms() - 1500.0).abs() < 1e-6);
        assert_eq!(anim.iteration_count, AnimationIterationCount::Infinite);
        assert_eq!(anim.direction, AnimationDirection::Alternate);
    }

    #[test]
    fn transition_shorthand_parses_from_stylesheet() {
        let (style, _) = style_for(
            "<body><p>x</p></body>",
            "p { transition: background-color 0.5s ease; }",
        );
        assert_eq!(style.transitions.len(), 1);
        let t = &style.transitions[0];
        assert_eq!(t.property, "background-color");
        assert!((t.duration.to_ms() - 500.0).abs() < 1e-6);
    }

    #[test]
    fn grid_gap_pair_sets_row_and_column() {
        let (style, _) = style_for(
            "<body><p>x</p></body>",
            "p { gap: 10px 20px; }",
        );
        assert_eq!(style.grid_gap, Length::Px(10.0));
        assert_eq!(style.grid_column_gap, Length::Px(20.0));
    }

    #[test]
    fn matches_selector_and_find() {
        let dom = crate::html::parse_html(
            "<body><div class='a'><span id='s'>x</span></div><div class='b'>y</div></body>",
        );
        let found = find_first_match(&dom.document, "#s").expect("id found");
        assert_eq!(crate::html::tag_name(&found).as_deref(), Some("span"));

        let all = find_all_matches(&dom.document, "div");
        assert_eq!(all.len(), 2);

        let all = find_all_matches(&dom.document, ".a span");
        assert_eq!(all.len(), 1);

        assert!(find_first_match(&dom.document, ".a > span").is_some());
        assert!(find_first_match(&dom.document, ".b > span").is_none());
        assert!(find_first_match(&dom.document, "#nope").is_none());
    }

    #[test]
    fn computed_style_map_roundtrip() {
        let (style, _) = style_for(
            "<body><p>x</p></body>",
            "p { color: #123456; opacity: 0.5; }",
        );
        let map = computed_style_to_map(&style);
        assert_eq!(map.get("color").unwrap(), "rgb(18, 52, 86)");
        assert_eq!(map.get("opacity").unwrap(), "0.5");
        assert!(map.contains_key("display"));
        // Single-property lookup shared with transitions.
        assert_eq!(
            style_property_value(&style, "color"),
            Some("rgb(18, 52, 86)".to_string())
        );
        assert_eq!(style_property_value(&style, "not-a-prop"), None);
    }
}
