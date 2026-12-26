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
#[derive(Debug, Clone, Default, PartialEq)]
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
            top: value.clone(),
            right: value.clone(),
            bottom: value.clone(),
            left: value,
        }
    }

    pub fn from_pair(vertical: Length, horizontal: Length) -> Self {
        Self {
            top: vertical.clone(),
            right: horizontal.clone(),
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
    ListItem,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    InlineTable,
    TableCaption,
    TableHeaderGroup,
    TableRowGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
    Contents,
    None,
}

impl Display {
    pub fn is_inline_level(&self) -> bool {
        matches!(self, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable)
    }
    pub fn is_table_internal(&self) -> bool {
        matches!(self, Display::TableRow | Display::TableCell | Display::TableCaption | Display::TableHeaderGroup | Display::TableRowGroup | Display::TableFooterGroup | Display::TableColumn | Display::TableColumnGroup)
    }
}

/// Position mode.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Sticky,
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

/// A CSS border line style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BorderStyle {
    #[default]
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

impl BorderStyle {
    pub fn parse(value: &str) -> Option<BorderStyle> {
        match value.trim().to_lowercase().as_str() {
            "none" => Some(BorderStyle::None),
            "hidden" => Some(BorderStyle::Hidden),
            "solid" => Some(BorderStyle::Solid),
            "dashed" => Some(BorderStyle::Dashed),
            "dotted" => Some(BorderStyle::Dotted),
            "double" => Some(BorderStyle::Double),
            "groove" => Some(BorderStyle::Groove),
            "ridge" => Some(BorderStyle::Ridge),
            "inset" => Some(BorderStyle::Inset),
            "outset" => Some(BorderStyle::Outset),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BorderStyle::None => "none",
            BorderStyle::Hidden => "hidden",
            BorderStyle::Solid => "solid",
            BorderStyle::Dashed => "dashed",
            BorderStyle::Dotted => "dotted",
            BorderStyle::Double => "double",
            BorderStyle::Groove => "groove",
            BorderStyle::Ridge => "ridge",
            BorderStyle::Inset => "inset",
            BorderStyle::Outset => "outset",
        }
    }

    /// Whether this style paints anything.
    pub fn is_visible(self) -> bool {
        !matches!(self, BorderStyle::None | BorderStyle::Hidden)
    }
}

impl ComputedStyle {
    /// Border style for one side (0 = top, 1 = right, 2 = bottom, 3 = left).
    pub fn border_style_at(&self, side: usize) -> BorderStyle {
        let style = self.border_styles[side.min(3)];
        if style.is_visible() {
            style
        } else if self.border_style != "none" && self.border_style != "hidden" {
            BorderStyle::parse(&self.border_style).unwrap_or(BorderStyle::Solid)
        } else {
            BorderStyle::None
        }
    }

    /// Border color for one side (0 = top, 1 = right, 2 = bottom, 3 = left).
    pub fn border_color_at(&self, side: usize) -> Color {
        let color = self.border_colors[side.min(3)];
        if color.a > 0.0 {
            color
        } else {
            self.border_color
        }
    }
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
    /// Per-side border colors in top/right/bottom/left order.
    pub border_colors: [Color; 4],
    /// Per-side border styles in top/right/bottom/left order.
    pub border_styles: [BorderStyle; 4],
    pub border_radius: BoxSides,
    pub outline_width: Length,
    pub outline_color: Color,
    pub outline_style: String,
    pub outline_offset: Length,
    pub aspect_ratio: Option<f32>,
    pub box_sizing: BoxSizing,

    // Colors & backgrounds
    pub color: Color,
    pub background_color: Color,
    pub background_image: Option<String>,
    pub background_size: BackgroundSize,
    pub background_position: String,
    pub background_repeat: String,
    /// border-box | padding-box | content-box
    pub background_clip: String,
    /// border-box | padding-box | content-box
    pub background_origin: String,
    pub box_shadow: Option<String>,
    pub text_shadow: Option<String>,
    pub text_indent: Length,
    pub object_position: String,
    pub word_break: String,
    pub overflow_wrap: String,
    pub text_overflow: String,
    /// `-webkit-line-clamp` / `line-clamp`: maximum number of painted lines.
    pub line_clamp: Option<usize>,
    pub justify_items: String,
    pub justify_self: String,

    // Text
    pub font_family: String,
    pub font_size: Length,
    pub font_weight: FontWeight,
    pub font_style: String, // normal, italic
    pub text_align: TextAlign,
    /// `direction`: "ltr" or "rtl".
    pub direction: String,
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
    /// `grid-template-areas` source text (quoted row strings).
    pub grid_template_areas: String,
    /// Named area or full `grid-area` shorthand.
    pub grid_area: String,
    /// `grid-auto-flow` (`row`, `column`, `dense`).
    pub grid_auto_flow: String,
    pub grid_auto_rows: String,
    pub grid_auto_columns: String,

    // Positioning
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
    pub left: Length,

    // Visibility
    pub visibility: Visibility,
    pub opacity: f32,
    pub overflow: Overflow,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,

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
    pub list_style_type: String,
    pub list_style_position: String,
    pub object_fit: String,
    pub border_collapse: String,
    /// `border-spacing: <h> <v>` (separate borders only). The CSS initial
    /// value is 2px, matching the browser UA default.
    pub border_spacing: (f32, f32),
    pub content: Option<String>,
    /// `filter` function list (raw text), empty when `none`.
    pub filter: String,
    /// `backdrop-filter` function list (raw text).
    pub backdrop_filter: String,
    /// `clip-path` (raw text), empty when `none`.
    pub clip_path: String,
    /// `mask-image` (raw text).
    pub mask_image: String,
    /// `mix-blend-mode` keyword.
    pub mix_blend_mode: String,
    /// `text-decoration-color`; `None` means "currentColor".
    pub text_decoration_color: Option<Color>,
    /// `text-decoration-style`: solid, dashed, dotted, double, wavy.
    pub text_decoration_style: String,
    /// `text-decoration-thickness`; `Auto` means "from the font".
    pub text_decoration_thickness: Length,
    /// `text-underline-offset`.
    pub text_underline_offset: Length,
    /// `scrollbar-color` (`thumb track`, raw text).
    pub scrollbar_color: String,
    /// `scrollbar-width`: auto, thin, none.
    pub scrollbar_width: String,
    /// Multicolumn layout: column count (`0` = auto).
    pub column_count: usize,
    pub column_width: Length,
    pub column_rule_width: Length,
    pub column_rule_color: Color,
    pub column_rule_style: String,
    /// `column-fill`: balance, auto.
    pub column_fill: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BoxSizing {
    #[default]
    ContentBox,
    BorderBox,
}

#[derive(Debug, Clone, PartialEq, Default)]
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
            border_colors: [Color::BLACK; 4],
            border_styles: [BorderStyle::None; 4],
            border_radius: BoxSides::all(Length::Px(0.0)),
            outline_width: Length::Px(0.0),
            outline_color: Color::BLACK,
            outline_style: "none".to_string(),
            outline_offset: Length::Px(0.0),
            aspect_ratio: None,
            box_sizing: BoxSizing::ContentBox,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background_image: None,
            background_size: BackgroundSize::Auto,
            background_position: "0% 0%".to_string(),
            background_repeat: "repeat".to_string(),
            background_clip: "border-box".to_string(),
            background_origin: "padding-box".to_string(),
            box_shadow: None,
            text_shadow: None,
            text_indent: Length::Px(0.0),
            object_position: "50% 50%".to_string(),
            word_break: "normal".to_string(),
            overflow_wrap: "normal".to_string(),
            text_overflow: "clip".to_string(),
            line_clamp: None,
            justify_items: "normal".to_string(),
            justify_self: "auto".to_string(),
            font_family: "sans-serif".to_string(),
            font_size: Length::Px(16.0),
            font_weight: FontWeight::Normal,
            font_style: "normal".to_string(),
            text_align: TextAlign::Left,
            direction: "ltr".to_string(),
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
            grid_template_areas: String::new(),
            grid_area: "auto".to_string(),
            grid_auto_flow: "row".to_string(),
            grid_auto_rows: String::new(),
            grid_auto_columns: String::new(),
            top: Length::Auto,
            right: Length::Auto,
            bottom: Length::Auto,
            left: Length::Auto,
            visibility: Visibility::Visible,
            opacity: 1.0,
            overflow: Overflow::Visible,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            transform: Transform::None,
            transform_origin: "50% 50%".to_string(),
            transitions: Vec::new(),
            animations: Vec::new(),
            cursor: "default".to_string(),
            z_index: 0,
            float: "none".to_string(),
            clear: "none".to_string(),
            vertical_align: "baseline".to_string(),
            list_style_type: "disc".to_string(),
            list_style_position: "outside".to_string(),
            object_fit: "fill".to_string(),
            border_collapse: "separate".to_string(),
            border_spacing: (2.0, 2.0),
            content: None,
            filter: String::new(),
            backdrop_filter: String::new(),
            clip_path: String::new(),
            mask_image: String::new(),
            mix_blend_mode: "normal".to_string(),
            text_decoration_color: None,
            text_decoration_style: "solid".to_string(),
            text_decoration_thickness: Length::Auto,
            text_underline_offset: Length::Px(0.0),
            scrollbar_color: String::new(),
            scrollbar_width: "auto".to_string(),
            column_count: 0,
            column_width: Length::Auto,
            column_rule_width: Length::Px(0.0),
            column_rule_color: Color::BLACK,
            column_rule_style: "none".to_string(),
            column_fill: "balance".to_string(),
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

    // Inherit from parent. Custom properties also flow into the layout root
    // (whose parent style is absent): the document element's `:root`
    // variables must reach the <body> subtree.
    if let Some(ps) = parent_style {
        inherit_style(&mut style, ps);
    }
    variables.inherit_from(parent_vars);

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
            // `::before`/`::after` rules never style the element itself.
            if rule.pseudo.is_some() {
                continue;
            }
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
        apply_override_list_to_style(&mut style, props, &variables, parent_font_px, root_font_size);
    }

    (style, variables)
}

/// Apply per-element override declarations (animations, transitions, `:hover`
/// pseudo state) onto an already-computed [`ComputedStyle`].
///
/// This is the paint-only fast path: instead of re-running the whole
/// `compute_style` cascade, animated values are hot-swapped into the existing
/// layout tree. Same semantics as the override block inside
/// [`compute_style`], which now delegates here.
pub fn apply_override_list_to_style(
    style: &mut ComputedStyle,
    props: &[(String, String)],
    variables: &CssVariables,
    parent_font_px: f32,
    root_font_size: f32,
) {
    for (property, value) in props {
        let decl = Declaration {
            property: property.to_lowercase(),
            value: parser::parse_declaration_value(value),
            important: false,
        };
        if !decl.property.starts_with("--") {
            apply_declaration(style, &decl, variables, parent_font_px, root_font_size);
        }
    }
}

/// Properties whose change can alter layout geometry (anything not in this
/// list only repaints). Used by the animation tick to decide between a full
/// relayout and the cheap paint-only path: browsers do exactly this split,
/// which is why a 60 fps `opacity`/`transform` animation never relayouts a
/// real page.
pub fn is_geometry_property(prop: &str) -> bool {
    let p = prop.to_lowercase();
    const GEOMETRY: &[&str] = &[
        "display", "position", "top", "right", "bottom", "left", "inset",
        "width", "height", "min-width", "max-width", "min-height", "max-height",
        "margin", "margin-top", "margin-right", "margin-bottom", "margin-left",
        "margin-block", "margin-inline", "padding", "padding-top", "padding-right",
        "padding-bottom", "padding-left", "padding-block", "padding-inline",
        "border", "border-top", "border-right", "border-bottom", "border-left",
        "border-width", "border-top-width", "border-right-width",
        "border-bottom-width", "border-left-width", "border-top-style",
        "border-right-style", "border-bottom-style", "border-left-style",
        "font-size", "font-family", "font-weight", "font-style", "font",
        "line-height", "letter-spacing", "word-spacing", "text-indent",
        "white-space", "text-align", "word-break", "overflow-wrap", "hyphens",
        "flex", "flex-grow", "flex-shrink", "flex-basis", "flex-direction",
        "flex-wrap", "flex-flow", "justify-content", "align-items", "align-self",
        "align-content", "order", "gap", "row-gap", "column-gap",
        "grid-template-columns", "grid-template-rows", "grid-template-areas",
        "grid-auto-columns", "grid-auto-rows", "grid-auto-flow", "grid-area",
        "grid-column", "grid-row", "place-items", "place-content",
        "columns", "column-count", "column-width", "column-fill", "column-span",
        "box-sizing", "overflow", "overflow-x", "overflow-y", "float", "clear",
        "content", "writing-mode", "direction", "transform-box", "zoom",
        "object-fit", "aspect-ratio", "visibility",
    ];
    GEOMETRY.contains(&p.as_str())
}

/// The paint-only properties the animation tick may hot-swap into the layout
/// tree without a relayout. `true` means "repaint only".
pub fn is_paint_only_property(prop: &str) -> bool {
    !is_geometry_property(prop)
}

/// Compute the style of a `::before` / `::after` pseudo-element.
///
/// Pseudo-elements inherit from their originating element and only pick up
/// declarations from rules that target the same pseudo-element. Returns
/// `None` when no rule targets it.
#[allow(clippy::too_many_arguments)] // mirrors compute_style's inputs
pub fn compute_pseudo_style(
    element: &Handle,
    pseudo: &str,
    stylesheets: &[StyleSheet],
    element_style: &ComputedStyle,
    element_vars: &CssVariables,
    siblings: &[Handle],
    element_index: usize,
    root_font_size: f32,
) -> Option<ComputedStyle> {
    let mut matched: Vec<(u32, &StyleRule)> = Vec::new();
    for sheet in stylesheets {
        for rule in &sheet.rules {
            if rule.pseudo.as_deref() != Some(pseudo) {
                continue;
            }
            for selector in &rule.selectors {
                if selector_matches(selector, element, siblings, element_index) {
                    matched.push((selector_specificity(selector), rule));
                    break;
                }
            }
        }
    }
    if matched.is_empty() {
        return None;
    }
    matched.sort_by_key(|(spec, _)| *spec);

    let mut style = ComputedStyle::default();
    inherit_style(&mut style, element_style);
    // Pseudo-elements are inline boxes unless a rule says otherwise.
    style.display = Display::Inline;
    style.content = None;

    let parent_font_px = element_style
        .font_size
        .to_px(root_font_size, root_font_size, 0.0, 0.0, 0.0);
    let mut variables = CssVariables::new();
    variables.inherit_from(element_vars);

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
    for decl in variable_decls {
        variables.set(decl.property.clone(), declaration_to_string(&decl.value));
    }
    for decl in normal_decls {
        apply_declaration(&mut style, decl, &variables, parent_font_px, root_font_size);
    }
    Some(style)
}

/// Split a `content` value into string / `attr()` tokens, dropping quotes.
fn split_content_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match c {
            '"' | '\'' => {
                if quote == Some(c) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(c);
                } else {
                    current.push(c);
                }
            }
            c if c.is_whitespace() && quote.is_none() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Resolve a pseudo-element's `content` value into displayable text.
pub fn content_text(style: &ComputedStyle, element: &Handle) -> Option<String> {
    let raw = style.content.as_ref()?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("normal")
    {
        return None;
    }
    let mut out = String::new();
    for token in split_content_tokens(trimmed) {
        let lower = token.to_lowercase();
        if let Some(rest) = lower.strip_prefix("attr(") {
            let name = rest.trim_end_matches(')').trim().to_string();
            if let Some(value) = html::get_attribute(element, &name) {
                out.push_str(&value);
            }
        } else if lower.starts_with("counter")
            || lower.starts_with("url(")
            || lower.starts_with("open-quote")
            || lower.starts_with("close-quote")
        {
            // Not rendered as text by this engine.
        } else {
            out.push_str(&decode_css_escapes(&token));
        }
    }
    Some(out)
}

/// Decode CSS string escapes: `\2022` (hex, up to six digits, optionally
/// followed by a space) and `\n`-style character escapes. The demo authors
/// bullets as `content: "\2022"`, which used to paint the literal
/// backslash-digit text instead of a bullet glyph.
fn decode_css_escapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            let mut j = i + 1;
            let mut hex = String::new();
            while j < chars.len() && hex.len() < 6 && chars[j].is_ascii_hexdigit() {
                hex.push(chars[j]);
                j += 1;
            }
            if !hex.is_empty() {
                if let Some(code) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                {
                    out.push(code);
                }
                // Skip the single whitespace that terminates an escape.
                if j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                i = j;
                continue;
            }
            // A non-hex character after the backslash escapes itself.
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn inherit_style(child: &mut ComputedStyle, parent: &ComputedStyle) {
    // Inherited properties
    child.color = parent.color;
    child.font_family = parent.font_family.clone();
    child.font_size = parent.font_size.clone();
    child.font_weight = parent.font_weight;
    child.font_style = parent.font_style.clone();
    child.text_align = parent.text_align;
    child.direction = parent.direction.clone();
    child.line_height = parent.line_height.clone();
    child.visibility = parent.visibility;
    child.letter_spacing = parent.letter_spacing.clone();
    child.word_spacing = parent.word_spacing.clone();
    child.text_transform = parent.text_transform.clone();
    child.white_space = parent.white_space.clone();
    child.text_shadow = parent.text_shadow.clone();
    child.text_indent = parent.text_indent.clone();
    child.word_break = parent.word_break.clone();
    child.overflow_wrap = parent.overflow_wrap.clone();
    child.list_style_type = parent.list_style_type.clone();
    child.list_style_position = parent.list_style_position.clone();
    child.cursor = parent.cursor.clone();
    child.border_collapse = parent.border_collapse.clone();
    child.visibility = parent.visibility;
    child.text_decoration_color = parent.text_decoration_color;
    child.text_decoration_style = parent.text_decoration_style.clone();
    child.text_decoration_thickness = parent.text_decoration_thickness.clone();
    child.text_underline_offset = parent.text_underline_offset.clone();
    child.scrollbar_color = parent.scrollbar_color.clone();
    child.scrollbar_width = parent.scrollbar_width.clone();
}

pub fn declaration_to_string(value: &DeclarationValue) -> String {
    match value {
        DeclarationValue::Color(c) => format!("rgba({}, {}, {}, {})", c.r, c.g, c.b, c.a),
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
        // Transforms and easings must round-trip as CSS text: keyframe and
        // transition interpolation works on strings, and the old `{:?}`
        // rendering produced `Rotate(Angle(45.0))` — which the value parser
        // correctly rejected, freezing transform animations.
        DeclarationValue::Transform(t) => t.to_css_string(),
        DeclarationValue::Time(t) => format!("{}ms", t.to_ms()),
        DeclarationValue::Easing(e) => easing_to_css_string(e),
        DeclarationValue::Variable(v) => format!("var({})", v),
        DeclarationValue::Raw(s) => s.clone(),
    }
}

/// Replace every `var(--name)` / `var(--name, fallback)` reference in `raw`
/// with its resolved value from `vars`. Returns `None` when any reference
/// cannot be resolved (the declaration then applies nothing, per spec).
fn substitute_var_refs(raw: &str, vars: &CssVariables) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let bytes: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut unresolved = false;
    while i < bytes.len() {
        if bytes[i..].starts_with(&['v', 'a', 'r', '(']) {
            let start = i + 4;
            let mut depth = 1i32;
            let mut j = start;
            while j < bytes.len() {
                if bytes[j] == '(' {
                    depth += 1;
                } else if bytes[j] == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if j >= bytes.len() {
                // Unbalanced: leave the rest untouched.
                out.extend(&bytes[i..]);
                break;
            }
            let inner: String = bytes[start..j].iter().collect();
            match vars.resolve(&inner) {
                Some(value) => out.push_str(&value),
                None => {
                    unresolved = true;
                }
            }
            i = j + 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if unresolved {
        None
    } else {
        Some(out)
    }
}

/// CSS text of an easing keyword, matching how it is authored.
fn easing_to_css_string(e: &crate::css::values::Easing) -> String {
    use crate::css::values::Easing;
    match e {
        Easing::Linear => "linear".into(),
        Easing::Ease => "ease".into(),
        Easing::EaseIn => "ease-in".into(),
        Easing::EaseOut => "ease-out".into(),
        Easing::EaseInOut => "ease-in-out".into(),
        Easing::CubicBezier(a, b, c, d) => {
            format!("cubic-bezier({:.3}, {:.3}, {:.3}, {:.3})", a, b, c, d)
        }
        Easing::Steps(n, pos) => match pos {
            crate::css::values::StepPosition::Start => format!("steps({}, start)", n),
            crate::css::values::StepPosition::End => format!("steps({}, end)", n),
            crate::css::values::StepPosition::Neither => format!("steps({})", n),
        },
    }
}

/// Split a shorthand value into tokens, keeping `url(...)` and `gradient(...)`
/// intact even when they contain spaces or commas.
fn split_background_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match c {
            '"' | '\'' => {
                if quote == Some(c) { quote = None; }
                else if quote.is_none() { quote = Some(c); }
                current.push(c);
            }
            '(' if quote.is_none() => { depth += 1; current.push(c); }
            ')' if quote.is_none() => { depth -= 1; current.push(c); }
            c if c.is_whitespace() && depth == 0 && quote.is_none() => {
                if !current.is_empty() { out.push(std::mem::take(&mut current)); }
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() { out.push(current); }
    out
}

fn apply_declaration(
    style: &mut ComputedStyle,
    decl: &Declaration,
    vars: &CssVariables,
    parent_font_px: f32,
    root_font_size: f32,
) {
    // Resolve CSS variable references, including `var(...)` nested anywhere
    // inside the value (gradient stop lists, calc(), shadows, ...).
    let substituted;
    let value = {
        let raw = declaration_to_string(&decl.value);
        if raw.contains("var(") {
            match substitute_var_refs(&raw, vars) {
                Some(sub) => {
                    substituted = parse_declaration_value_from_str(&sub);
                    &substituted
                }
                None => return, // unresolved variable: the declaration is invalid
            }
        } else {
            &decl.value
        }
    };

    match decl.property.as_str() {
        // Display & position
        "display" => {
            style.display = parse_display(value);
        }
        "position" => {
            style.position = parse_position(value);
        }
        "top" => style.top = value.as_length().unwrap_or(Length::Auto),
        "right" => style.right = value.as_length().unwrap_or(Length::Auto),
        "bottom" => style.bottom = value.as_length().unwrap_or(Length::Auto),
        "left" => style.left = value.as_length().unwrap_or(Length::Auto),
        "inset" => {
            let sides = parse_box_sides_auto(value);
            style.top = sides.top;
            style.right = sides.right;
            style.bottom = sides.bottom;
            style.left = sides.left;
        }
        "inset-inline" => {
            let sides = parse_box_sides_auto(value);
            style.left = sides.left;
            style.right = sides.right;
        }
        "inset-block" => {
            let sides = parse_box_sides_auto(value);
            style.top = sides.top;
            style.bottom = sides.bottom;
        }
        "inset-inline-start" => style.left = value.as_length().unwrap_or(Length::Auto),
        "inset-inline-end" => style.right = value.as_length().unwrap_or(Length::Auto),
        "inset-block-start" => style.top = value.as_length().unwrap_or(Length::Auto),
        "inset-block-end" => style.bottom = value.as_length().unwrap_or(Length::Auto),
        // Logical sizes map onto physical ones for horizontal writing modes.
        "inline-size" => style.width = value.as_length().unwrap_or(Length::Auto),
        "block-size" => style.height = value.as_length().unwrap_or(Length::Auto),
        "min-inline-size" => style.min_width = value.as_length().unwrap_or(Length::Auto),
        "min-block-size" => style.min_height = value.as_length().unwrap_or(Length::Auto),
        "max-inline-size" => style.max_width = value.as_length().unwrap_or(Length::None),
        "max-block-size" => style.max_height = value.as_length().unwrap_or(Length::None),
        // Logical margins/padding.
        "margin-inline" => {
            let sides = parse_box_sides(value);
            style.margin.left = sides.left;
            style.margin.right = sides.right;
        }
        "margin-block" => {
            let sides = parse_box_sides(value);
            style.margin.top = sides.top;
            style.margin.bottom = sides.bottom;
        }
        "margin-inline-start" => style.margin.left = value.as_length().unwrap_or(Length::Px(0.0)),
        "margin-inline-end" => style.margin.right = value.as_length().unwrap_or(Length::Px(0.0)),
        "margin-block-start" => style.margin.top = value.as_length().unwrap_or(Length::Px(0.0)),
        "margin-block-end" => style.margin.bottom = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-inline" => {
            let sides = parse_box_sides(value);
            style.padding.left = sides.left;
            style.padding.right = sides.right;
        }
        "padding-block" => {
            let sides = parse_box_sides(value);
            style.padding.top = sides.top;
            style.padding.bottom = sides.bottom;
        }
        "padding-inline-start" => style.padding.left = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-inline-end" => style.padding.right = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-block-start" => style.padding.top = value.as_length().unwrap_or(Length::Px(0.0)),
        "padding-block-end" => style.padding.bottom = value.as_length().unwrap_or(Length::Px(0.0)),
        "border-inline-color" => {
            let sides = parse_color_sides(value);
            style.border_colors[3] = sides[0];
            style.border_colors[1] = sides[1];
        }
        "border-block-color" => {
            let sides = parse_color_sides(value);
            style.border_colors[0] = sides[0];
            style.border_colors[2] = sides[1];
        }
        "border-inline-style" => {
            let bs = keyword(value)
                .and_then(|v| BorderStyle::parse(&v))
                .unwrap_or(BorderStyle::None);
            style.border_styles[1] = bs;
            style.border_styles[3] = bs;
        }
        "border-block-style" => {
            let bs = keyword(value)
                .and_then(|v| BorderStyle::parse(&v))
                .unwrap_or(BorderStyle::None);
            style.border_styles[0] = bs;
            style.border_styles[2] = bs;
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
        "border-block-width" => {
            let sides = parse_box_sides(value);
            style.border_width.top = sides.top.clone();
            style.border_width.bottom = sides.bottom.clone();
        }
        "border-inline-width" => {
            let sides = parse_box_sides(value);
            style.border_width.left = sides.left.clone();
            style.border_width.right = sides.right.clone();
        }
        "border-color" => {
            let sides = parse_color_sides(value);
            style.border_color = sides[0];
            style.border_colors = sides;
        }
        "border-top-color" => style.border_colors[0] = value.as_color().unwrap_or(Color::BLACK),
        "border-right-color" => style.border_colors[1] = value.as_color().unwrap_or(Color::BLACK),
        "border-bottom-color" => style.border_colors[2] = value.as_color().unwrap_or(Color::BLACK),
        "border-left-color" => style.border_colors[3] = value.as_color().unwrap_or(Color::BLACK),
        "border-style" => {
            let styles = parse_border_styles(value);
            style.border_style = match styles.iter().find(|s| s.is_visible()) {
                Some(first) => first.as_str().to_string(),
                None => "none".to_string(),
            };
            style.border_styles = styles;
        }
        "border-top-style" => {
            let bs = keyword(value)
                .and_then(|v| BorderStyle::parse(&v))
                .unwrap_or(BorderStyle::None);
            style.border_styles[0] = bs;
            style.border_style = bs.as_str().to_string();
        }
        "border-right-style" => {
            let bs = keyword(value)
                .and_then(|v| BorderStyle::parse(&v))
                .unwrap_or(BorderStyle::None);
            style.border_styles[1] = bs;
            style.border_style = bs.as_str().to_string();
        }
        "border-bottom-style" => {
            let bs = keyword(value)
                .and_then(|v| BorderStyle::parse(&v))
                .unwrap_or(BorderStyle::None);
            style.border_styles[2] = bs;
            style.border_style = bs.as_str().to_string();
        }
        "border-left-style" => {
            let bs = keyword(value)
                .and_then(|v| BorderStyle::parse(&v))
                .unwrap_or(BorderStyle::None);
            style.border_styles[3] = bs;
            style.border_style = bs.as_str().to_string();
        }
        "border" => {
            if declaration_to_string(value).trim().eq_ignore_ascii_case("none") {
                style.border_width = BoxSides::all(Length::Px(0.0));
                style.border_styles = [BorderStyle::None; 4];
                style.border_style = "none".to_string();
            } else {
                let (width, bs, color) = parse_border_shorthand(value);
                if let Some(w) = width {
                    style.border_width = BoxSides::all(w);
                }
                if let Some(bs) = bs {
                    style.border_styles = [bs; 4];
                    style.border_style = bs.as_str().to_string();
                }
                if let Some(c) = color {
                    style.border_colors = [c; 4];
                    style.border_color = c;
                }
            }
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let side = match decl.property.as_str() {
                "border-right" => 1,
                "border-bottom" => 2,
                "border-left" => 3,
                _ => 0,
            };
            let (width, bs, color) = parse_border_shorthand(value);
            if let Some(w) = width {
                match side {
                    0 => style.border_width.top = w,
                    1 => style.border_width.right = w,
                    2 => style.border_width.bottom = w,
                    _ => style.border_width.left = w,
                }
            }
            if let Some(bs) = bs {
                style.border_styles[side] = bs;
                style.border_style = bs.as_str().to_string();
            }
            if let Some(c) = color {
                style.border_colors[side] = c;
                style.border_color = c;
            }
        }
        "border-radius" => {
            style.border_radius = parse_border_radius(value);
        }
        "border-top-left-radius" => style.border_radius.top = value.as_length().unwrap_or(Length::Px(0.0)),
        "border-top-right-radius" => style.border_radius.right = value.as_length().unwrap_or(Length::Px(0.0)),
        "border-bottom-right-radius" => style.border_radius.bottom = value.as_length().unwrap_or(Length::Px(0.0)),
        "border-bottom-left-radius" => style.border_radius.left = value.as_length().unwrap_or(Length::Px(0.0)),
        "box-shadow" => {
            style.box_shadow = Some(declaration_to_string(value));
        }
        "outline" => {
            let str_val = declaration_to_string(value);
            for token in split_background_tokens(&str_val) {
                if let Some(c) = Color::parse(&token) {
                    style.outline_color = c;
                } else if matches!(token.as_str(), "none" | "solid" | "dashed" | "dotted") {
                    style.outline_style = token.clone();
                } else if let Some(l) = Length::parse(&token) {
                    style.outline_width = l;
                }
            }
            if str_val == "none" {
                style.outline_width = Length::Px(0.0);
                style.outline_style = "none".to_string();
            }
        }
        "outline-width" => style.outline_width = value.as_length().unwrap_or(Length::Px(0.0)),
        "outline-color" => {
            if let Some(c) = value.as_color() { style.outline_color = c; }
        }
        "outline-style" => {
            if let Some(s) = value.as_string() { style.outline_style = s.to_string(); }
        }
        "outline-offset" => style.outline_offset = value.as_length().unwrap_or(Length::Px(0.0)),
        "aspect-ratio" => {
            let str_val = declaration_to_string(value);
            if let Some((a, b)) = str_val.split_once('/') {
                let w = a.trim().parse::<f32>().ok();
                let h = b.trim().parse::<f32>().ok();
                if let (Some(w), Some(h)) = (w, h) {
                    if h > 0.0 { style.aspect_ratio = Some(w / h); }
                }
            } else if let Ok(r) = str_val.parse::<f32>() {
                if r > 0.0 { style.aspect_ratio = Some(r); }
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
        "background-color" => {
            if let Some(c) = value.as_color() {
                style.background_color = c;
            } else if let Some(s) = value.as_string() {
                if let Some(c) = Color::parse(s) {
                    style.background_color = c;
                }
            }
        }
        "background" => {
            let str_val = declaration_to_string(value);
            // Parse color, url(...), gradient, size/position/repeat tokens.
            for token in split_background_tokens(&str_val) {
                if let Some(c) = Color::parse(&token) {
                    style.background_color = c;
                } else if token.starts_with("url(") || token.contains("gradient(") {
                    style.background_image = Some(token.clone());
                } else if token == "cover" {
                    style.background_size = BackgroundSize::Cover;
                } else if token == "contain" {
                    style.background_size = BackgroundSize::Contain;
                } else if matches!(token.as_str(), "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round") {
                    style.background_repeat = token.clone();
                } else if let Some(l) = Length::parse(&token) {
                    style.background_position = format!("{} {}", l, l);
                } else if token.contains('/') {
                    let (pos, size) = token.split_once('/').unwrap();
                    if !pos.trim().is_empty() {
                        style.background_position = pos.trim().to_string();
                    }
                    let size = size.trim();
                    if size == "cover" {
                        style.background_size = BackgroundSize::Cover;
                    } else if size == "contain" {
                        style.background_size = BackgroundSize::Contain;
                    } else {
                        let parts: Vec<&str> = size.split_whitespace().collect();
                        if let Some(w) = Length::parse(parts[0]) {
                            let h = parts.get(1).and_then(|s| Length::parse(s)).unwrap_or(Length::Auto);
                            style.background_size = BackgroundSize::Lengths(w, h);
                        }
                    }
                }
            }
        }
        "background-image" => {
            if let Some(s) = value.as_string() {
                style.background_image = Some(s.to_string());
            }
        }
        "background-size" => {
            let str_val = declaration_to_string(value);
            let lower = str_val.to_lowercase();
            if lower == "cover" {
                style.background_size = BackgroundSize::Cover;
            } else if lower == "contain" {
                style.background_size = BackgroundSize::Contain;
            } else if let DeclarationValue::LengthPair(w, h) = value {
                style.background_size = BackgroundSize::Lengths(w.clone(), h.clone());
            } else if let Some(l) = value.as_length() {
                style.background_size = BackgroundSize::Lengths(l.clone(), Length::Auto);
            }
        }
        "background-position" => {
            style.background_position = declaration_to_string(value);
        }
        "background-repeat" => {
            style.background_repeat = declaration_to_string(value);
        }

        // Text
        "font" => {
            // Minimal shorthand: [style] [weight] size[/line-height] family
            let str_val = declaration_to_string(value);
            let mut parts = str_val.split_whitespace().peekable();
            while let Some(part) = parts.next() {
                match part.to_lowercase().as_str() {
                    "italic" | "oblique" => style.font_style = part.to_string(),
                    "bold" | "bolder" => style.font_weight = FontWeight::Bold,
                    "normal" => {}
                    _ => {
                        if let Some(len) = Length::parse(part) {
                            style.font_size = match len {
                                Length::Em(v) => Length::Px(parent_font_px * v),
                                Length::Rem(v) => Length::Px(root_font_size * v),
                                Length::Percent(v) => Length::Px(parent_font_px * v / 100.0),
                                other => other,
                            };
                            if let Some(lh) = part.split_once('/').map(|(_, l)| l) {
                                if let Ok(n) = lh.parse::<f32>() {
                                    style.line_height = Length::Em(n);
                                } else if let Some(l) = Length::parse(lh) {
                                    style.line_height = l;
                                }
                            }
                        } else {
                            let family: String = std::iter::once(part).chain(parts).collect::<Vec<_>>().join(" ");
                            style.font_family = family;
                            break;
                        }
                    }
                }
            }
        }
        "font-family" => {
            if let Some(s) = value.as_string() {
                style.font_family = s.to_string();
            }
        }
        "font-size" => {
            let keyword_scale = match value.as_string() {
                Some("xx-small") => Some(0.625),
                Some("x-small") => Some(0.75),
                Some("small") => Some(0.875),
                Some("medium") => Some(1.0),
                Some("large") => Some(1.125),
                Some("x-large") => Some(1.5),
                Some("xx-large") => Some(2.0),
                Some("xxx-large") => Some(3.0),
                Some("smaller") => Some(1.0 / 1.2),
                Some("larger") => Some(1.2),
                _ => None,
            };
            if let Some(scale) = keyword_scale {
                style.font_size = Length::Px(parent_font_px * scale);
            } else if let Some(l) = value.as_length() {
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
        "direction" => {
            if let Some(k) = keyword(value) {
                style.direction = if k == "rtl" { "rtl".to_string() } else { "ltr".to_string() };
            }
        }
        "text-align" => {
            style.text_align = match value.as_string() {
                Some("left") | Some("start") => TextAlign::Left,
                Some("end") => TextAlign::Right,
                Some("right") => TextAlign::Right,
                Some("center") => TextAlign::Center,
                Some("justify") => TextAlign::Justify,
                _ => TextAlign::Left,
            }
        }
        "line-height" => {
            if let Some(l) = value.as_length() {
                style.line_height = l.clone();
            } else if let Some(n) = value.as_number() {
                // Unitless line-height is a multiplier
                style.line_height = Length::Em(n);
            }
        }
        "filter" => set_raw_or_none(&mut style.filter, value),
        "backdrop-filter" | "-webkit-backdrop-filter" => {
            set_raw_or_none(&mut style.backdrop_filter, value)
        }
        "clip-path" => set_raw_or_none(&mut style.clip_path, value),
        "mask-image" | "-webkit-mask-image" => set_raw_or_none(&mut style.mask_image, value),
        "mask" => {
            // `mask: <image> …` — keep only the image part.
            let text = declaration_to_string(value);
            if text.contains("url(") || text.contains("gradient(") {
                style.mask_image = text;
            }
        }
        "mix-blend-mode" => {
            if let Some(k) = keyword(value) {
                style.mix_blend_mode = k;
            }
        }
        "background-blend-mode" | "isolation" | "will-change" | "contain" => {}
        "text-decoration-color" => {
            style.text_decoration_color = value.as_color();
        }
        "text-decoration-style" => {
            if let Some(k) = keyword(value) {
                style.text_decoration_style = k;
            }
        }
        "text-decoration-thickness" => {
            style.text_decoration_thickness = value.as_length().unwrap_or(Length::Auto);
        }
        "text-underline-offset" | "text-underline-position" => {
            style.text_underline_offset = value.as_length().unwrap_or(Length::Auto);
        }
        "scrollbar-color" => {
            let text = declaration_to_string(value);
            style.scrollbar_color = if text.trim().eq_ignore_ascii_case("auto") {
                String::new()
            } else {
                text.trim().to_string()
            };
        }
        "scrollbar-width" => {
            if let Some(k) = keyword(value) {
                style.scrollbar_width = k;
            }
        }
        "column-count" => {
            style.column_count = match value.as_number() {
                Some(n) if n >= 1.0 => n as usize,
                _ => 0,
            };
        }
        "column-width" => {
            style.column_width = value.as_length().unwrap_or(Length::Auto);
        }
        "columns" => {
            // `columns: <width> || <count>`
            if let DeclarationValue::List(items) = value {
                for item in items {
                    if let Some(n) = item.as_number() {
                        if n >= 1.0 {
                            style.column_count = n as usize;
                        }
                    } else if let Some(l) = item.as_length() {
                        style.column_width = l;
                    }
                }
            } else if let Some(l) = value.as_length() {
                style.column_width = l;
            } else if let Some(n) = value.as_number() {
                if n >= 1.0 {
                    style.column_count = n as usize;
                }
            }
        }
        "column-rule-width" => {
            style.column_rule_width = value.as_length().unwrap_or(Length::Px(0.0));
        }
        "column-rule-style" => {
            if let Some(k) = keyword(value) {
                style.column_rule_style = k;
            }
        }
        "column-rule-color" => {
            if let Some(c) = value.as_color() {
                style.column_rule_color = c;
            }
        }
        "column-rule" => {
            if let DeclarationValue::List(items) = value {
                for item in items {
                    if let Some(c) = item.as_color() {
                        style.column_rule_color = c;
                    } else if let Some(k) = keyword(item) {
                        if BorderStyle::parse(&k).is_some() {
                            style.column_rule_style = k;
                        }
                    } else if let Some(l) = item.as_length() {
                        style.column_rule_width = l;
                    }
                }
            } else {
                let text = declaration_to_string(value);
                for token in text.split_whitespace() {
                    if let Some(c) = Color::parse(token) {
                        style.column_rule_color = c;
                    } else if BorderStyle::parse(token).is_some() {
                        style.column_rule_style = token.to_string();
                    } else if let Some(l) = Length::parse(token) {
                        style.column_rule_width = l;
                    }
                }
            }
            if style.column_rule_width == Length::Px(0.0)
                && style.column_rule_style != "none"
            {
                style.column_rule_width = Length::Px(1.0);
            }
        }
        "column-fill" => {
            if let Some(k) = keyword(value) {
                style.column_fill = k;
            }
        }
        "text-decoration" => {
            // Shorthand: <line> <style> <color> <thickness> in any order.
            let text = declaration_to_string(value);
            let mut lines: Vec<String> = Vec::new();
            for token in text.split_whitespace() {
                let lower = token.to_lowercase();
                match lower.as_str() {
                    "underline" | "overline" | "line-through" | "blink" => lines.push(lower),
                    "solid" | "double" | "dotted" | "dashed" | "wavy" => {
                        style.text_decoration_style = lower;
                    }
                    "auto" => style.text_decoration_thickness = Length::Auto,
                    "from-font" => style.text_decoration_thickness = Length::Auto,
                    "none" => {}
                    _ => {
                        if let Some(length) = Length::parse(token) {
                            match length {
                                Length::Auto | Length::None => {}
                                _ => style.text_decoration_thickness = length,
                            }
                        } else if let Some(color) = Color::parse(token) {
                            style.text_decoration_color = Some(color);
                        }
                    }
                }
            }
            style.text_decoration = if lines.is_empty() {
                "none".to_string()
            } else {
                lines.join(" ")
            };
        }
        "letter-spacing" => {
            if let Some(l) = value.as_length() {
                style.letter_spacing = l.clone();
            }
        }
        "word-spacing" => {
            if let Some(l) = value.as_length() {
                style.word_spacing = l.clone();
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
                style.grid_gap = l.clone();
                if decl.property == "gap" {
                    style.grid_column_gap = l;
                }
            } else if let DeclarationValue::LengthPair(row, col) = value {
                style.grid_gap = row.clone();
                style.grid_column_gap = col.clone();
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
            } else if let DeclarationValue::List(items) = value {
                style.grid_row = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" / ");
            }
        }
        "grid-area" => {
            if let Some(s) = value.as_string() {
                style.grid_area = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_area = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" / ");
            }
        }
        "grid-template-areas" => {
            if let Some(s) = value.as_string() {
                style.grid_template_areas = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_template_areas = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        "grid-auto-flow" => {
            if let Some(s) = value.as_string() {
                style.grid_auto_flow = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_auto_flow = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        "grid-auto-rows" => {
            if let Some(s) = value.as_string() {
                style.grid_auto_rows = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_auto_rows = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        "grid-auto-columns" => {
            if let Some(s) = value.as_string() {
                style.grid_auto_columns = s.to_string();
            } else if let DeclarationValue::List(items) = value {
                style.grid_auto_columns = items
                    .iter()
                    .map(declaration_to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        "grid-template" => {
            // `grid-template: <rows> / <columns>`
            if let Some(s) = value.as_string() {
                if let Some((rows_part, cols_part)) = s.split_once('/') {
                    style.grid_template_rows = rows_part.trim().to_string();
                    style.grid_template_columns = cols_part.trim().to_string();
                } else {
                    style.grid_template_rows = s.trim().to_string();
                }
            }
        }
        "grid" | "grid-template-shorthand" => {}
        "grid-column-start" => {
            if let Some(s) = value.as_string() {
                style.grid_column = format!("{} / auto", s);
            } else if let Some(n) = value.as_number() {
                style.grid_column = format!("{} / auto", n as i32);
            }
        }
        "grid-column-end" => {
            if let Some(s) = value.as_string() {
                let start = style.grid_column.split('/').next().unwrap_or("auto").trim().to_string();
                style.grid_column = format!("{} / {}", start, s);
            }
        }
        "grid-row-start" => {
            if let Some(s) = value.as_string() {
                style.grid_row = format!("{} / auto", s);
            } else if let Some(n) = value.as_number() {
                style.grid_row = format!("{} / auto", n as i32);
            }
        }
        "grid-row-end" => {
            if let Some(s) = value.as_string() {
                let start = style.grid_row.split('/').next().unwrap_or("auto").trim().to_string();
                style.grid_row = format!("{} / {}", start, s);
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
            let ov = match keyword(value).as_deref() {
                Some("hidden") => Overflow::Hidden,
                Some("scroll") => Overflow::Scroll,
                Some("auto") => Overflow::Auto,
                _ => Overflow::Visible,
            };
            style.overflow = ov;
            style.overflow_x = ov;
            style.overflow_y = ov;
        }
        "overflow-x" => {
            style.overflow_x = match keyword(value).as_deref() {
                Some("hidden") => Overflow::Hidden,
                Some("scroll") => Overflow::Scroll,
                Some("auto") => Overflow::Auto,
                _ => Overflow::Visible,
            }
        }
        "overflow-y" => {
            style.overflow_y = match keyword(value).as_deref() {
                Some("hidden") => Overflow::Hidden,
                Some("scroll") => Overflow::Scroll,
                Some("auto") => Overflow::Auto,
                _ => Overflow::Visible,
            }
        }
        "list-style-type" => {
            if let Some(s) = keyword(value) { style.list_style_type = s; }
        }
        "list-style-position" => {
            if let Some(s) = keyword(value) { style.list_style_position = s; }
        }
        "list-style" => {
            if let Some(s) = value.as_string() {
                if s.starts_with("inside") || s.starts_with("outside") {
                    style.list_style_position = s.split_whitespace().next().unwrap().to_string();
                } else if s != "none" {
                    style.list_style_type = s.split_whitespace().next().unwrap().to_string();
                } else {
                    style.list_style_type = "none".to_string();
                }
            }
        }
        "object-fit" => {
            if let Some(s) = keyword(value) { style.object_fit = s; }
        }
        "border-collapse" => {
            if let Some(s) = keyword(value) { style.border_collapse = s; }
        }
        "border-spacing" => {
            // one value applies to both axes; two values are <h> <v>.
            let lengths: Vec<String> = match value {
                DeclarationValue::List(items) => items.iter().map(declaration_to_string).collect(),
                other => vec![declaration_to_string(other)],
            };
            let parse_px = |s: &str| -> Option<f32> {
                let s = s.trim().to_lowercase();
                s.strip_suffix("px").and_then(|v| v.trim().parse().ok())
                    .or_else(|| s.parse().ok())
            };
            if lengths.len() >= 2 {
                if let (Some(h), Some(v)) = (parse_px(&lengths[0]), parse_px(&lengths[1])) {
                    style.border_spacing = (h, v);
                }
            } else if let Some(hv) = lengths.first().and_then(|s| parse_px(s)) {
                style.border_spacing = (hv, hv);
            }
        }
        "content" => {
            style.content = Some(declaration_to_string(value));
        }

        // Shadows, text extras, object fitting
        "text-shadow" => {
            let text = declaration_to_string(value);
            if text.trim().eq_ignore_ascii_case("none") || text.trim().is_empty() {
                style.text_shadow = None;
            } else {
                style.text_shadow = Some(text);
            }
        }
        "text-indent" => style.text_indent = value.as_length().unwrap_or(Length::Px(0.0)),
        "line-clamp" | "-webkit-line-clamp" => {
            let count = value
                .as_number()
                .map(|n| n as usize)
                .or_else(|| value.as_string().and_then(|s| s.trim().parse::<usize>().ok()));
            style.line_clamp = count.filter(|n| *n > 0);
        }
        "text-overflow" => {
            if let Some(k) = keyword(value) {
                style.text_overflow = k;
            }
        }
        "word-break" => {
            if let Some(k) = keyword(value) {
                style.word_break = k;
            }
        }
        "overflow-wrap" | "word-wrap" => {
            if let Some(k) = keyword(value) {
                style.overflow_wrap = k;
            }
        }
        "object-position" => style.object_position = declaration_to_string(value),
        "background-clip" => {
            if let Some(k) = keyword(value) {
                style.background_clip = k;
            }
        }
        "background-origin" => {
            if let Some(k) = keyword(value) {
                style.background_origin = k;
            }
        }
        "justify-items" => {
            if let Some(k) = keyword(value) {
                style.justify_items = k;
            }
        }
        "justify-self" => {
            if let Some(k) = keyword(value) {
                style.justify_self = k;
            }
        }
        "place-items" => {
            style.align_items = parse_align_items(value);
            if let Some(k) = keyword(value) {
                style.justify_items = k;
            }
        }
        "place-content" => {
            style.align_content = parse_align_items(value);
        }
        "place-self" => {
            style.align_self = Some(parse_align_items(value));
            if let Some(k) = keyword(value) {
                style.justify_self = k;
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
/// Store a raw value, or clear it when the declaration says `none`.
fn set_raw_or_none(slot: &mut String, value: &DeclarationValue) {
    let text = declaration_to_string(value);
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("none") {
        slot.clear();
    } else {
        *slot = text.to_string();
    }
}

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
        Some("list-item") => Display::ListItem,
        Some("flex") => Display::Flex,
        Some("inline-flex") => Display::InlineFlex,
        Some("grid") => Display::Grid,
        Some("inline-grid") => Display::InlineGrid,
        Some("table") => Display::Table,
        Some("inline-table") => Display::InlineTable,
        Some("table-caption") => Display::TableCaption,
        Some("table-header-group") => Display::TableHeaderGroup,
        Some("table-row-group") => Display::TableRowGroup,
        Some("table-footer-group") => Display::TableFooterGroup,
        Some("table-row") => Display::TableRow,
        Some("table-cell") => Display::TableCell,
        Some("table-column") => Display::TableColumn,
        Some("table-column-group") => Display::TableColumnGroup,
        Some("contents") => Display::Contents,
        Some("none") => Display::None,
        _ => Display::Block,
    }
}

fn parse_position(value: &DeclarationValue) -> Position {
    match keyword(value).as_deref() {
        Some("relative") => Position::Relative,
        Some("absolute") => Position::Absolute,
        Some("fixed") => Position::Fixed,
        Some("sticky") | Some("-webkit-sticky") => Position::Sticky,
        _ => Position::Static,
    }
}

fn parse_box_sides(value: &DeclarationValue) -> BoxSides {
    match value {
        DeclarationValue::Length(l) => BoxSides::all(l.clone()),
        DeclarationValue::LengthPair(a, b) => BoxSides::from_pair(a.clone(), b.clone()),
        DeclarationValue::LengthQuad(t, r, b, l) => BoxSides::from_quad(t.clone(), r.clone(), b.clone(), l.clone()),
        DeclarationValue::List(items) => {
            let lengths: Vec<Length> = items
                .iter()
                .filter_map(|v| v.as_length())
                .collect();
            match lengths.len() {
                1 => BoxSides::all(lengths[0].clone()),
                2 => BoxSides::from_pair(lengths[0].clone(), lengths[1].clone()),
                4 => BoxSides::from_quad(lengths[0].clone(), lengths[1].clone(), lengths[2].clone(), lengths[3].clone()),
                _ => BoxSides::all(Length::Px(0.0)),
            }
        }
        _ => BoxSides::all(Length::Px(0.0)),
    }
}

/// Shorthand box sides that may also be `auto` (used by `inset`).
fn parse_box_sides_auto(value: &DeclarationValue) -> BoxSides {
    parse_box_sides(value)
}

/// Parse a `border-color`-style list of 1-4 colors.
fn parse_color_sides(value: &DeclarationValue) -> [Color; 4] {
    let text = declaration_to_string(value);
    let mut colors: Vec<Color> = Vec::new();
    for token in split_background_tokens(&text) {
        if let Some(color) = Color::parse(&token) {
            colors.push(color);
        }
    }
    match colors.len() {
        0 => [Color::BLACK; 4],
        1 => [colors[0]; 4],
        2 => [colors[0], colors[1], colors[0], colors[1]],
        3 => [colors[0], colors[1], colors[2], colors[1]],
        _ => [colors[0], colors[1], colors[2], colors[3]],
    }
}

/// Parse a `border-style`-style list of 1-4 keywords.
fn parse_border_styles(value: &DeclarationValue) -> [BorderStyle; 4] {
    let text = declaration_to_string(value);
    let mut styles: Vec<BorderStyle> = Vec::new();
    for token in split_background_tokens(&text) {
        if let Some(bs) = BorderStyle::parse(&token) {
            styles.push(bs);
        }
    }
    match styles.len() {
        0 => [BorderStyle::None; 4],
        1 => [styles[0]; 4],
        2 => [styles[0], styles[1], styles[0], styles[1]],
        3 => [styles[0], styles[1], styles[2], styles[1]],
        _ => [styles[0], styles[1], styles[2], styles[3]],
    }
}

/// Parse `border: 1px solid red` (any order) into its three components.
fn parse_border_shorthand(value: &DeclarationValue) -> (Option<Length>, Option<BorderStyle>, Option<Color>) {
    let text = declaration_to_string(value);
    let mut width = None;
    let mut line_style = None;
    let mut color = None;
    for token in split_background_tokens(&text) {
        let lower = token.to_lowercase();
        match lower.as_str() {
            "thin" => {
                width = Some(Length::Px(1.0));
                continue;
            }
            "medium" => {
                width = Some(Length::Px(3.0));
                continue;
            }
            "thick" => {
                width = Some(Length::Px(5.0));
                continue;
            }
            _ => {}
        }
        if let Some(bs) = BorderStyle::parse(&token) {
            line_style = Some(bs);
            continue;
        }
        if let Some(c) = Color::parse(&token) {
            color = Some(c);
            continue;
        }
        if let Some(l) = Length::parse(&token) {
            width = Some(l);
        }
    }
    (width, line_style, color)
}

/// Parse border-radius, supporting 1-4 values and slash-separated horizontal/vertical radii.
/// Elliptical radii (`10px 20px / 30px`) have no representation in `BoxSides`
/// (one radius per corner), so the horizontal radii before the slash win —
/// previously the vertical values silently shifted into the BR/BL slots.
fn parse_border_radius(value: &DeclarationValue) -> BoxSides {
    fn from_list(items: &[DeclarationValue]) -> Option<BoxSides> {
        let horizontal: &[DeclarationValue] = match items
            .iter()
            .position(|v| matches!(v, DeclarationValue::Identify(s) | DeclarationValue::Raw(s) if s.trim() == "/"))
        {
            Some(slash) => &items[..slash],
            None => items,
        };
        let lengths: Vec<Length> = horizontal.iter().filter_map(|v| v.as_length()).collect();
        match lengths.len() {
            1 => Some(BoxSides::all(lengths[0].clone())),
            2 => Some(BoxSides::from_quad(lengths[0].clone(), lengths[1].clone(), lengths[0].clone(), lengths[1].clone())),
            3 => Some(BoxSides::from_quad(lengths[0].clone(), lengths[1].clone(), lengths[2].clone(), lengths[1].clone())),
            4 => Some(BoxSides::from_quad(lengths[0].clone(), lengths[1].clone(), lengths[2].clone(), lengths[3].clone())),
            _ => None,
        }
    }
    match value {
        DeclarationValue::Length(l) => BoxSides::all(l.clone()),
        DeclarationValue::LengthPair(a, b) => BoxSides::from_quad(a.clone(), b.clone(), a.clone(), b.clone()),
        DeclarationValue::LengthQuad(a, b, c, d) => BoxSides::from_quad(a.clone(), b.clone(), c.clone(), d.clone()),
        DeclarationValue::List(items) => from_list(items).unwrap_or_else(|| BoxSides::all(Length::Px(0.0))),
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
        // The shorthand may arrive comma-less: `transform 220ms, box-shadow
        // 220ms` tokenises into a flat list and serialises back space-joined,
        // so a property keyword following a complete item must start a new
        // segment instead of overwriting the property (which used to leave
        // only the LAST transitioned property animating).
        let mut property: Option<String> = None;
        let mut duration = Time(0.0, values::TimeUnit::Ms);
        let mut delay = Time(0.0, values::TimeUnit::Ms);
        let mut timing = Easing::Ease;
        let mut timing_set = false;
        let mut times = 0usize;
        let mut started = false;
        let mut flush = |transitions: &mut Vec<Transition>,
                         property: &mut Option<String>,
                         duration: Time,
                         delay: Time,
                         timing: Easing,
                         started: bool| {
            if started {
                transitions.push(Transition {
                    property: property
                        .take()
                        .unwrap_or_else(|| "all".to_string()),
                    duration,
                    timing_function: timing,
                    delay,
                });
            }
        };
        for token in split_ws_parens(&part) {
            let token = token.trim_end_matches(',');
            if token.is_empty() {
                continue;
            }
            if let Some(t) = Time::parse(token) {
                if times == 0 {
                    duration = t;
                } else if times == 1 {
                    delay = t;
                }
                times += 1;
                started = true;
            } else if let Some(e) = Easing::parse(token) {
                timing = e;
                timing_set = true;
                started = true;
            } else if property.is_some() && (times > 0 || timing_set) {
                flush(
                    &mut transitions,
                    &mut property,
                    duration,
                    delay,
                    timing.clone(),
                    started,
                );
                duration = Time(0.0, values::TimeUnit::Ms);
                delay = Time(0.0, values::TimeUnit::Ms);
                timing = Easing::Ease;
                timing_set = false;
                times = 0;
                property = Some(token.to_string());
                started = true;
            } else {
                property = Some(token.to_string());
                started = true;
            }
        }
        flush(
            &mut transitions,
            &mut property,
            duration,
            delay,
            timing,
            started,
        );
    }
    transitions
}

/// Split on whitespace at paren depth zero, keeping `cubic-bezier(…)` and
/// `steps(…)` groups whole.
fn split_ws_parens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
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
        Selector::PseudoClass(inner, pseudo) => {
            // State pseudo-classes (:hover, :focus, :active) are not active
            // during normal matching. :hover is handled by the runtime hover system.
            match pseudo.as_str() {
                "hover" | "active" | "focus" | "focus-within" | "focus-visible" | "visited" => false,
                // Structural/other pseudo-classes we don't model: be permissive.
                _ => selector_matches(inner, element, siblings, element_index),
            }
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
        SimpleSelector::NthLastChild(nth) => {
            nth.matches(siblings.len().saturating_sub(1).saturating_sub(element_index))
        }
        SimpleSelector::FirstOfType => type_index(element, siblings, element_index).0 == 0,
        SimpleSelector::LastOfType => {
            let (idx, total) = type_index(element, siblings, element_index);
            total > 0 && idx + 1 == total
        }
        SimpleSelector::NthOfType(nth) => nth.matches(type_index(element, siblings, element_index).0),
        SimpleSelector::OnlyOfType => {
            let (idx, total) = type_index(element, siblings, element_index);
            total == 1 && idx == 0
        }
        SimpleSelector::Empty => html::children(element).iter().all(|child| {
            if html::is_element(child) {
                false
            } else {
                html::get_text(child)
                    .map(|t| t.trim().is_empty())
                    .unwrap_or(true)
            }
        }),
        SimpleSelector::Not(inner) => {
            !simple_selector_matches(inner, element, siblings, element_index)
        }
        SimpleSelector::Is(groups) | SimpleSelector::Where(groups) => groups.iter().any(|group| {
            group
                .iter()
                .all(|s| simple_selector_matches(s, element, siblings, element_index))
        }),
        SimpleSelector::Has(inners) => inners.iter().any(|inner| has_descendant_match(element, inner)),
        SimpleSelector::PseudoClass(name) => pseudo_class_matches(name, element),
    }
}

/// Does any descendant of `root` match `selector`? Backs `:has()`.
fn has_descendant_match(root: &Handle, selector: &Selector) -> bool {
    fn walk(node: &Handle, selector: &Selector) -> bool {
        let siblings = element_siblings(node);
        let index = siblings
            .iter()
            .position(|sibling| std::rc::Rc::ptr_eq(sibling, node))
            .unwrap_or(0);
        if selector_matches(selector, node, &siblings, index) {
            return true;
        }
        html::children(node)
            .into_iter()
            .filter(|child| html::is_element(child))
            .any(|child| walk(&child, selector))
    }
    html::children(root)
        .into_iter()
        .filter(|child| html::is_element(child))
        .any(|child| walk(&child, selector))
}

/// Element siblings of `element`, so nested selectors can use `:nth-child`.
fn element_siblings(element: &Handle) -> Vec<Handle> {
    match element_parent(element) {
        Some(parent) => html::children(&parent)
            .into_iter()
            .filter(|child| html::is_element(child))
            .collect(),
        None => vec![element.clone()],
    }
}

/// Index of `element` among same-tag siblings, plus the total count of that tag.
fn type_index(element: &Handle, siblings: &[Handle], element_index: usize) -> (usize, usize) {
    let tag = html::tag_name(element);
    let mut idx = 0usize;
    let mut total = 0usize;
    for (i, sibling) in siblings.iter().enumerate() {
        if html::tag_name(sibling) == tag {
            if i < element_index {
                idx += 1;
            }
            total += 1;
        }
    }
    (idx, total)
}

/// Pseudo-classes that depend only on the document (not on pointer/keyboard
/// state). Dynamic states such as `:hover` are applied by the app as style
/// overrides and deliberately do not match here.
pub fn pseudo_class_matches(name: &str, element: &Handle) -> bool {
    let name = name.trim().to_lowercase();
    let tag = html::tag_name(element).unwrap_or_default();
    if let Some(lang) = name.strip_prefix("lang(") {
        let want = lang.trim().trim_end_matches(')').trim_matches(|c| c == '"' || c == '\'');
        let have = html::get_attribute(element, "lang").unwrap_or_default();
        return !want.is_empty() && have.to_lowercase().starts_with(&want.to_lowercase());
    }
    let is_form_control = matches!(
        tag.as_str(),
        "input" | "button" | "select" | "textarea" | "option" | "optgroup" | "fieldset"
    );
    match name.as_str() {
        "root" => tag == "html",
        "link" | "any-link" => {
            matches!(tag.as_str(), "a" | "area" | "link")
                && html::get_attribute(element, "href").is_some()
        }
        "checked" => {
            html::get_attribute(element, "checked").is_some()
                || html::get_attribute(element, "selected").is_some()
        }
        "default" | "indeterminate" => false,
        "disabled" => html::get_attribute(element, "disabled").is_some(),
        "enabled" => is_form_control && html::get_attribute(element, "disabled").is_none(),
        "required" => html::get_attribute(element, "required").is_some(),
        "optional" => is_form_control && html::get_attribute(element, "required").is_none(),
        "read-only" => html::get_attribute(element, "readonly").is_some(),
        "read-write" => {
            matches!(tag.as_str(), "input" | "textarea")
                && html::get_attribute(element, "readonly").is_none()
        }
        "placeholder-shown" => {
            html::get_attribute(element, "placeholder").is_some()
                && html::get_attribute(element, "value").map(|v| v.is_empty()).unwrap_or(true)
        }
        "valid" => true,
        "invalid" => false,
        "in-range" | "out-of-range" => false,
        // Dynamic/user-action states: never match in the static cascade.
        "hover" | "active" | "focus" | "focus-within" | "focus-visible" | "visited"
        | "target" | "target-within" | "fullscreen" | "autofill" => false,
        // Unknown pseudo-classes do not match rather than matching everything.
        _ => false,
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
pub fn selector_specificity(selector: &Selector) -> u32 {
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
        | SimpleSelector::NthLastChild(_)
        | SimpleSelector::FirstOfType
        | SimpleSelector::LastOfType
        | SimpleSelector::NthOfType(_)
        | SimpleSelector::OnlyOfType
        | SimpleSelector::Empty
        | SimpleSelector::PseudoClass(_) => 1 << 8,
        SimpleSelector::Not(inner) => simple_specificity(inner),
        SimpleSelector::Is(groups) => groups
            .iter()
            .map(|group| group.iter().map(simple_specificity).sum::<u32>())
            .max()
            .unwrap_or(0),
        SimpleSelector::Where(_) => 0,
        SimpleSelector::Has(inners) => inners
            .iter()
            .map(|inner| selector_specificity(inner))
            .max()
            .unwrap_or(0),
    }
}

// ---------------------------------------------------------------------------
// Computed style serialization (IPC get-style, transition capture)
// ---------------------------------------------------------------------------

/// Serialize a single computed style property to its CSS string form.
/// Returns `None` for unknown property names.
pub fn style_property_value(style: &ComputedStyle, property: &str) -> Option<String> {
    let out = match property {
        "display" => match style.display {
            Display::Block => "block",
            Display::Inline => "inline",
            Display::InlineBlock => "inline-block",
            Display::ListItem => "list-item",
            Display::Flex => "flex",
            Display::InlineFlex => "inline-flex",
            Display::Grid => "grid",
            Display::InlineGrid => "inline-grid",
            Display::Table => "table",
            Display::InlineTable => "inline-table",
            Display::TableCaption => "table-caption",
            Display::TableHeaderGroup => "table-header-group",
            Display::TableRowGroup => "table-row-group",
            Display::TableFooterGroup => "table-footer-group",
            Display::TableRow => "table-row",
            Display::TableCell => "table-cell",
            Display::TableColumn => "table-column",
            Display::TableColumnGroup => "table-column-group",
            Display::Contents => "contents",
            Display::None => "none",
        }.to_string(),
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
        "direction" => style.direction.clone(),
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
        "grid-template-areas" => style.grid_template_areas.clone(),
        "grid-area" => style.grid_area.clone(),
        "grid-auto-flow" => style.grid_auto_flow.clone(),
        "grid-auto-rows" => style.grid_auto_rows.clone(),
        "grid-auto-columns" => style.grid_auto_columns.clone(),
        "grid-column" => style.grid_column.clone(),
        "grid-row" => style.grid_row.clone(),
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
        "aspect-ratio" => match style.aspect_ratio {
            Some(ratio) if ratio > 0.0 => ratio.to_string(),
            _ => "auto".to_string(),
        },
        "transform" => style.transform.to_css_string(),
        "object-fit" => style.object_fit.clone(),
        "object-position" => style.object_position.clone(),
        "box-shadow" => style.box_shadow.clone().unwrap_or_else(|| "none".to_string()),
        "text-shadow" => style.text_shadow.clone().unwrap_or_else(|| "none".to_string()),
        "text-indent" => style.text_indent.to_string(),
        "text-overflow" => style.text_overflow.clone(),
        "line-clamp" | "-webkit-line-clamp" => style
            .line_clamp
            .map(|n| n.to_string())
            .unwrap_or_else(|| "none".to_string()),
        "word-break" => style.word_break.clone(),
        "overflow-wrap" | "word-wrap" => style.overflow_wrap.clone(),
        "overflow-x" => format!("{:?}", style.overflow_x).to_lowercase(),
        "overflow-y" => format!("{:?}", style.overflow_y).to_lowercase(),
        "background-size" => background_size_to_string(&style.background_size),
        "background-position" => style.background_position.clone(),
        "background-repeat" => style.background_repeat.clone(),
        "background-clip" => style.background_clip.clone(),
        "background-origin" => style.background_origin.clone(),
        "border-radius" => format_box_sides_str(&style.border_radius),
        "border-top-width" => style.border_width.top.to_string(),
        "border-right-width" => style.border_width.right.to_string(),
        "border-bottom-width" => style.border_width.bottom.to_string(),
        "border-left-width" => style.border_width.left.to_string(),
        "border-top-color" => color_to_string(style.border_color_at(0)),
        "border-right-color" => color_to_string(style.border_color_at(1)),
        "border-bottom-color" => color_to_string(style.border_color_at(2)),
        "border-left-color" => color_to_string(style.border_color_at(3)),
        "border-top-style" => style.border_style_at(0).as_str().to_string(),
        "border-right-style" => style.border_style_at(1).as_str().to_string(),
        "border-bottom-style" => style.border_style_at(2).as_str().to_string(),
        "border-left-style" => style.border_style_at(3).as_str().to_string(),
        "border-collapse" => style.border_collapse.clone(),
        "outline-width" => style.outline_width.to_string(),
        "outline-style" => style.outline_style.to_string(),
        "outline-color" => color_to_string(style.outline_color),
        "outline-offset" => style.outline_offset.to_string(),
        "list-style-type" => style.list_style_type.clone(),
        "list-style-position" => style.list_style_position.clone(),
        "align-self" => style
            .align_self
            .map(|value| format!("{:?}", value).to_lowercase())
            .unwrap_or_else(|| "auto".to_string()),
        "justify-items" => style.justify_items.clone(),
        "justify-self" => style.justify_self.clone(),
        "top" => style.top.to_string(),
        "right" => style.right.to_string(),
        "bottom" => style.bottom.to_string(),
        "left" => style.left.to_string(),
        "content" => style.content.clone().unwrap_or_else(|| "normal".to_string()),
        "filter" => none_if_empty(&style.filter),
        "backdrop-filter" => none_if_empty(&style.backdrop_filter),
        "clip-path" => none_if_empty(&style.clip_path),
        "mask-image" => none_if_empty(&style.mask_image),
        "mix-blend-mode" => style.mix_blend_mode.clone(),
        "text-decoration-color" => style
            .text_decoration_color
            .map(color_to_string)
            .unwrap_or_else(|| "currentcolor".to_string()),
        "text-decoration-style" => style.text_decoration_style.clone(),
        "text-decoration-thickness" => style.text_decoration_thickness.to_string(),
        "text-underline-offset" => style.text_underline_offset.to_string(),
        "scrollbar-color" => {
            if style.scrollbar_color.is_empty() {
                "auto".to_string()
            } else {
                style.scrollbar_color.clone()
            }
        }
        "scrollbar-width" => style.scrollbar_width.clone(),
        "column-count" => {
            if style.column_count == 0 {
                "auto".to_string()
            } else {
                style.column_count.to_string()
            }
        }
        "column-width" => style.column_width.to_string(),
        "column-rule-width" => style.column_rule_width.to_string(),
        "column-rule-style" => style.column_rule_style.clone(),
        "column-rule-color" => color_to_string(style.column_rule_color),
        "column-fill" => style.column_fill.clone(),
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
        "transform",
        "box-shadow",
        "border-radius",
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

fn none_if_empty(value: &str) -> String {
    if value.trim().is_empty() {
        "none".to_string()
    } else {
        value.to_string()
    }
}

fn background_size_to_string(size: &BackgroundSize) -> String {
    match size {
        BackgroundSize::Auto => "auto".to_string(),
        BackgroundSize::Cover => "cover".to_string(),
        BackgroundSize::Contain => "contain".to_string(),
        BackgroundSize::Lengths(w, h) => format!("{} {}", w, h),
    }
}

fn color_to_string(color: Color) -> String {
    if color.a >= 1.0 {
        format!("rgb({}, {}, {})", color.r, color.g, color.b)
    } else {
        format!("rgba({}, {}, {}, {:.3})", color.r, color.g, color.b, color.a)
    }
}

// (kept byte-identical formatting with the parser's spaced-rgba output so
// shadow/transition serialisations round-trip through every consumer)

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
        let sheets = std::slice::from_ref(&sheet);
        let body = crate::html::find_first_by_tag(&dom.document, "body").unwrap();
        let children: Vec<Handle> = crate::html::children(&body)
            .into_iter()
            .filter(crate::html::is_element)
            .collect();
        let target = children[0].clone();
        let overrides = HashMap::new();
        // Walk the variable chain the way `layout_document` does: html (the
        // `:root` rules) -> body -> target, so custom properties defined on
        // the document element resolve for descendants.
        let html_el = crate::html::find_first_by_tag(&dom.document, "html")
            .unwrap_or_else(|| dom.document.clone());
        let html_siblings: Vec<Handle> = crate::html::children(&dom.document)
            .into_iter()
            .filter(crate::html::is_element)
            .collect();
        let (_, root_vars) = compute_style(
            &html_el,
            sheets,
            None,
            &CssVariables::new(),
            0,
            &html_siblings,
            16.0,
            &overrides,
        );
        let (_, body_vars) = compute_style(
            &body,
            sheets,
            None,
            &root_vars,
            0,
            &html_siblings,
            16.0,
            &overrides,
        );
        let (style, _) = compute_style(
            &target,
            sheets,
            None,
            &body_vars,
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

// ---------------------------------------------------------------------------
// Built-in user-agent stylesheet
// ---------------------------------------------------------------------------

/// Default styles for standard HTML elements, applied at the lowest cascade
/// priority by the layout engine so that plain HTML renders sensibly even
/// without an external stylesheet.
pub fn ua_stylesheet() -> &'static str {
    r#"
    html { display: block; }
    /* Browsers give <body> a default 8px margin; pages without a stylesheet
       otherwise butt their content against the window edge. */
    body { display: block; margin: 8px; }
    address, article, aside, blockquote, dd, details, dialog, div, dl, dt,
    fieldset, figcaption, figure, footer, form, header, hgroup, main, nav,
    pre, section, summary { display: block; }
    h1 { font-size: 2em; font-weight: bold; margin: 0.67em 0; }
    h2 { font-size: 1.5em; font-weight: bold; margin: 0.75em 0; }
    h3 { font-size: 1.17em; font-weight: bold; margin: 0.83em 0; }
    h4 { font-size: 1em; font-weight: bold; margin: 1em 0; }
    h5 { font-size: 0.83em; font-weight: bold; margin: 1.33em 0; }
    h6 { font-size: 0.67em; font-weight: bold; margin: 1.67em 0; }
    p { margin: 1em 0; }
    blockquote { margin: 1em 40px; }
    dl, ul, ol, figure { margin: 1em 0; }
    ul, ol { padding-left: 40px; }
    ul { list-style-type: disc; }
    ol { list-style-type: decimal; }
    ul ul { list-style-type: circle; }
    li { display: list-item; }
    dd { margin-left: 40px; }
    pre { font-family: monospace; white-space: pre; }
    hr { height: 0; border: 1px solid #808080; margin: 0.5em 0; }
    a { color: #0000ee; text-decoration: underline; }
    b, strong { font-weight: bold; }
    i, em, cite, dfn, var { font-style: italic; }
    code, kbd, samp, tt, pre { font-family: monospace; }
    small, sub, sup { font-size: 0.83em; }
    mark { background-color: yellow; color: black; }
    ins { text-decoration: underline; }
    del, s, strike { text-decoration: line-through; }
    legend { padding: 0 2px; }
    fieldset { border: 2px solid #c0c0c0; padding: 8px; margin: 4px 2px; }
    dialog { border: 2px solid #808080; background-color: white; padding: 12px; }
    summary { display: list-item; font-weight: bold; }
    table { display: table; border-collapse: separate; }
    caption { display: table-caption; text-align: center; }
    thead { display: table-header-group; }
    tbody, tfoot { display: table-row-group; }
    tr { display: table-row; }
    th, td { display: table-cell; padding: 2px 6px; }
    th { font-weight: bold; text-align: center; }
    a, abbr, acronym, b, bdi, bdo, big, cite, code, data, del, dfn, em, i,
    ins, kbd, mark, q, rp, rt, ruby, s, samp, small, span, strong, sub, sup,
    time, tt, u, var, wbr, br { display: inline; }
    img, svg, video, canvas, iframe, embed, object { display: inline-block; }
    video { background-color: #000000; }
    button, input, select, textarea, meter, progress { display: inline-block; }
    button, input, select, textarea {
        border: 2px solid #767676;
        background-color: #efefef;
        color: #000000;
        padding: 2px 4px;
    }
    button { padding: 2px 10px; }
    textarea { padding: 4px; }
    progress { border: 1px solid #808080; background-color: #efefef; }
    meter { border: 1px solid #808080; background-color: #efefef; }
    label { display: inline; }
    audio:not([controls]) { display: none; }
    head, title, meta, link, base, style, script, template, option, optgroup,
    datalist, source, track, param, area, col, colgroup { display: none; }
    [hidden] { display: none; }
    [dir="rtl"] { direction: rtl; }
    [dir="ltr"] { direction: ltr; }
    bdo[dir] { unicode-bidi: bidi-override; }
    html, body { color: #000000; }
    body { display: block; background-color: #ffffff; }
    /* The paragraph default is 1em; Firefox also zeroes the indented lists'
       outer margins on nested lists via UA rules. Keep the simple form. */
    /* <details> shows only its summary until opened. */
    details:not([open]) > :not(summary) { display: none; }
    dialog:not([open]) { display: none; }
    picture { display: contents; }
    noscript, search, menu { display: block; }
    menu { margin: 1em 0; padding-left: 40px; }
    output, ruby, rt { display: inline; }
    rt { font-size: 0.75em; }
    rp { display: none; }
    figcaption { display: block; }
    fieldset > legend { float: left; }
    bdo { unicode-bidi: bidi-override; }
    input[type="hidden"] { display: none; }
    input[type="checkbox"], input[type="radio"] {
        width: 13px;
        height: 13px;
        padding: 0;
        border: 1px solid #767676;
        background-color: #ffffff;
    }
    input[type="radio"] { border-radius: 50%; }
    textarea { white-space: pre-wrap; }
    iframe { border: 2px inset #808080; }
    marquee { display: block; overflow: hidden; white-space: nowrap; }
    "#
}

/// Lazily parsed UA stylesheet for reuse across layouts.
pub(crate) fn ua_stylesheet_parsed() -> &'static StyleSheet {
    use std::sync::OnceLock;
    static SHEET: OnceLock<StyleSheet> = OnceLock::new();
    SHEET.get_or_init(|| parser::StyleSheet::parse(ua_stylesheet()))
}
