// CSS parser — parses stylesheets into rules with selectors and declarations.

use std::collections::HashMap;

use crate::css::values::{Color, Easing, Length, Time, Transform};
use crate::css::Keyframe;

/// A parsed CSS stylesheet.
#[derive(Debug, Clone, Default)]
pub struct StyleSheet {
    pub rules: Vec<StyleRule>,
    /// @keyframes definitions, keyed by animation name.
    pub keyframes: HashMap<String, Vec<Keyframe>>,
    /// `@font-face` declarations.
    pub font_faces: Vec<FontFaceRule>,
}

/// One `@font-face` block.
#[derive(Debug, Clone, Default)]
pub struct FontFaceRule {
    pub family: String,
    /// Raw `src` value, e.g. `url(fonts/Inter.woff2) format("woff2")`.
    pub src: String,
    pub weight: String,
    pub style: String,
}

/// A single CSS rule: selectors + declarations.
#[derive(Debug, Clone)]
pub struct StyleRule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    /// Media query condition from an enclosing `@media` block, if any.
    pub media: Option<String>,
    /// Pseudo-element this rule targets (`before`, `after`, `marker`, …).
    /// Rules with a pseudo-element never style the element itself.
    pub pseudo: Option<String>,
}

/// The environment that media queries are evaluated against.
#[derive(Debug, Clone, Copy)]
pub struct MediaEnv {
    pub width: f32,
    pub height: f32,
    pub prefers_dark: bool,
    pub reduced_motion: bool,
}

impl Default for MediaEnv {
    fn default() -> Self {
        Self {
            width: 1024.0,
            height: 768.0,
            prefers_dark: false,
            reduced_motion: false,
        }
    }
}

impl MediaEnv {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            ..Self::default()
        }
    }
}

/// Resolve a media-query length (`700px`, `40em`, `50vw`) to pixels.
fn media_length_px(value: &str) -> f32 {
    let v = value.trim();
    let nums: String = v
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    let n: f32 = nums.parse().unwrap_or(0.0);
    let unit = v[nums.len()..].trim();
    match unit {
        "em" | "rem" | "" => n * 16.0,
        "px" => n,
        _ => n,
    }
}

/// Evaluate one media feature such as `min-width: 700px` or `(hover)`.
fn media_feature_matches(feature: &str, env: &MediaEnv) -> bool {
    let f = feature.trim().to_lowercase();
    // Range syntax: `width >= 700px`.
    if let Some((lhs, rhs)) = f.split_once(">=") {
        let val = media_length_px(rhs);
        return match lhs.trim() {
            "width" => env.width >= val,
            "height" => env.height >= val,
            _ => false,
        };
    }
    if let Some((lhs, rhs)) = f.split_once("<=") {
        let val = media_length_px(rhs);
        return match lhs.trim() {
            "width" => env.width <= val,
            "height" => env.height <= val,
            _ => false,
        };
    }
    let (name, value) = match f.split_once(':') {
        Some((n, v)) => (n.trim().to_string(), v.trim().to_string()),
        None => (f.clone(), String::new()),
    };
    match name.as_str() {
        "min-width" => env.width >= media_length_px(&value),
        "max-width" => env.width <= media_length_px(&value),
        "width" => (env.width - media_length_px(&value)).abs() < 0.5,
        "min-height" => env.height >= media_length_px(&value),
        "max-height" => env.height <= media_length_px(&value),
        "height" => (env.height - media_length_px(&value)).abs() < 0.5,
        "orientation" => {
            if value == "portrait" {
                env.height >= env.width
            } else {
                env.width > env.height
            }
        }
        "prefers-color-scheme" => (value == "dark") == env.prefers_dark,
        "prefers-reduced-motion" => (value == "reduce") == env.reduced_motion,
        "prefers-contrast" => value == "no-preference" || value.is_empty(),
        "hover" | "any-hover" => value != "none",
        "pointer" | "any-pointer" => value != "none",
        "display-mode" => value == "browser",
        "color" => true,
        "min-resolution" | "max-resolution" | "resolution" => true,
        "min-aspect-ratio" | "max-aspect-ratio" | "aspect-ratio" => {
            let ratio = |s: &str| -> Option<f32> {
                let (a, b) = s.split_once('/')?;
                let a: f32 = a.trim().parse().ok()?;
                let b: f32 = b.trim().parse().ok()?;
                if b == 0.0 {
                    None
                } else {
                    Some(a / b)
                }
            };
            let Some(want) = ratio(&value) else {
                return false;
            };
            let have = if env.height > 0.0 {
                env.width / env.height
            } else {
                1.0
            };
            match name.as_str() {
                "min-aspect-ratio" => have >= want,
                "max-aspect-ratio" => have <= want,
                _ => (have - want).abs() < 0.01,
            }
        }
        _ => false,
    }
}

/// Does a single media query (no comma) match the environment?
fn single_media_query_matches(query: &str, env: &MediaEnv) -> bool {
    let mut s = query.trim().to_lowercase();
    if s.is_empty() {
        return true;
    }
    let mut negated = false;
    if let Some(rest) = s.strip_prefix("not ") {
        negated = true;
        s = rest.trim().to_string();
    } else if let Some(rest) = s.strip_prefix("only ") {
        s = rest.trim().to_string();
    }

    let mut matched = true;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut plain = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '(' {
            let start = i + 1;
            let mut j = start;
            while j < chars.len() && chars[j] != ')' {
                j += 1;
            }
            let feature: String = chars[start..j.min(chars.len())].iter().collect();
            if !media_feature_matches(&feature, env) {
                matched = false;
            }
            i = j + 1;
            continue;
        }
        plain.push(c);
        i += 1;
    }
    for token in plain.split_whitespace() {
        match token {
            "and" | "or" | "" => {}
            "screen" | "all" => {}
            // Anything else is a media type we do not render (print, speech…)
            _ => matched = false,
        }
    }
    if negated {
        !matched
    } else {
        matched
    }
}

/// Evaluate a (possibly comma-separated) media query list.
pub fn media_matches(query: &str, env: &MediaEnv) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    for part in split_top_level(query, ',') {
        if single_media_query_matches(part.trim(), env) {
            return true;
        }
    }
    false
}

/// A CSS selector.
#[derive(Debug, Clone, PartialEq)]
pub enum Selector {
    /// * — matches any element
    Universal,
    /// div — matches by tag name
    Type(String),
    /// .class — matches by class
    Class(String),
    /// #id — matches by id
    Id(String),
    /// [attr] — matches if attribute present
    AttributePresent(String),
    /// [attr=value] — matches if attribute equals value
    AttributeEquals(String, String),
    /// [attr~=value] — matches if attribute contains value as whitespace-separated word
    AttributeIncludes(String, String),
    /// [attr^=value] — matches if attribute starts with value
    AttributeStartsWith(String, String),
    /// [attr$=value] — matches if attribute ends with value
    AttributeEndsWith(String, String),
    /// [attr*=value] — matches if attribute contains value
    AttributeSubstring(String, String),
    /// [attr|=value] — matches if attribute equals value or starts with `value-`
    AttributeDashEquals(String, String),
    /// descendant combinator: A B
    Descendant(Box<Selector>, Box<Selector>),
    /// child combinator: A > B
    Child(Box<Selector>, Box<Selector>),
    /// adjacent sibling: A + B
    AdjacentSibling(Box<Selector>, Box<Selector>),
    /// general sibling: A ~ B
    GeneralSibling(Box<Selector>, Box<Selector>),
    /// compound selector: tag.class#id[attr] — all must match
    Compound(Vec<SimpleSelector>),
    /// :first-child
    FirstChild(Box<Selector>),
    /// :last-child
    LastChild(Box<Selector>),
    /// :nth-child(n)
    NthChild(Box<Selector>, Nth),
    /// :not(selector)
    Not(Box<Selector>, Box<Selector>),
    /// :hover, :active, :focus — pseudo-classes (state-based)
    PseudoClass(Box<Selector>, String),
}

/// A simple selector (one component of a compound selector).
#[derive(Debug, Clone, PartialEq)]
pub enum SimpleSelector {
    Universal,
    Type(String),
    Class(String),
    Id(String),
    AttributePresent(String),
    AttributeEquals(String, String),
    AttributeIncludes(String, String),
    AttributeStartsWith(String, String),
    AttributeEndsWith(String, String),
    AttributeSubstring(String, String),
    AttributeDashEquals(String, String),
    FirstChild,
    LastChild,
    NthChild(Nth),
    NthLastChild(Nth),
    FirstOfType,
    LastOfType,
    NthOfType(Nth),
    OnlyOfType,
    Empty,
    Not(Box<SimpleSelector>),
    /// :is(...) — matches when any selector group matches
    Is(Vec<Vec<SimpleSelector>>),
    /// :where(...) — same as :is(), but contributes zero specificity
    Where(Vec<Vec<SimpleSelector>>),
    /// :has(selector) — matches when a descendant matches the inner selector
    Has(Vec<Selector>),
    PseudoClass(String),
}

/// nth-child expression: odd, even, an+b
#[derive(Debug, Clone, PartialEq)]
pub enum Nth {
    Odd,
    Even,
    AnPlusB { a: i32, b: i32 },
}

impl Nth {
    pub fn matches(&self, index: usize) -> bool {
        let i = index as i32 + 1; // 1-indexed
        match self {
            Nth::Odd => i % 2 == 1,
            Nth::Even => i % 2 == 0,
            Nth::AnPlusB { a, b } => {
                if *a == 0 {
                    i == *b
                } else {
                    let diff = i - b;
                    diff % a == 0 && diff / a >= 0
                }
            }
        }
    }
}

/// A single CSS declaration: property: value.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub property: String,
    pub value: DeclarationValue,
    pub important: bool,
}

/// The value of a declaration — can be a single value or a list.
#[derive(Debug, Clone, PartialEq)]
pub enum DeclarationValue {
    Color(Color),
    Length(Length),
    LengthPair(Length, Length),
    LengthQuad(Length, Length, Length, Length),
    String(String),
    Number(f32),
    Integer(i32),
    Bool(bool),
    Identify(String),
    List(Vec<DeclarationValue>),
    Transform(Transform),
    Time(Time),
    Easing(Easing),
    /// var(--name) — CSS variable reference
    Variable(String),
    /// Unparsed/raw value
    Raw(String),
}

impl DeclarationValue {
    pub fn as_color(&self) -> Option<Color> {
        match self {
            DeclarationValue::Color(c) => Some(*c),
            _ => None,
        }
    }

    pub fn as_length(&self) -> Option<Length> {
        match self {
            DeclarationValue::Length(l) => Some(l.clone()),
            _ => None,
        }
    }

    pub fn as_string(&self) -> Option<&str> {
        match self {
            DeclarationValue::String(s) => Some(s),
            DeclarationValue::Identify(s) => Some(s),
            // Raw values (url(...), grid lines like "1 / 3", …) are usable as
            // strings so properties such as background-image keep working.
            DeclarationValue::Raw(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f32> {
        match self {
            DeclarationValue::Number(n) => Some(*n),
            DeclarationValue::Integer(n) => Some(*n as f32),
            _ => None,
        }
    }
}

/// Parse a CSS stylesheet from a string.
pub fn parse_stylesheet(css: &str) -> StyleSheet {
    let mut sheet = StyleSheet::default();
    parse_rules_into(css, None, &mut sheet);
    sheet
}

/// Split `prelude { body } rest` off the front of `s`.
fn split_block(s: &str) -> Option<(String, String, &str)> {
    let brace = s.find('{')?;
    let prelude = s[..brace].trim().to_string();
    let mut depth = 1i32;
    let mut close = None;
    for (i, c) in s[brace + 1..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(brace + 1 + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let body = s[brace + 1..close].to_string();
    Some((prelude, body, &s[close + 1..]))
}

/// Recursively parse rules, tracking the enclosing `@media` condition.
fn parse_rules_into(css: &str, media: Option<&str>, sheet: &mut StyleSheet) {
    let mut remaining = css;
    loop {
        remaining = remaining.trim_start();
        if remaining.is_empty() {
            break;
        }
        if remaining.starts_with("/*") {
            match remaining.find("*/") {
                Some(end) => {
                    remaining = &remaining[end + 2..];
                    continue;
                }
                None => break,
            }
        }
        let Some((prelude, body, rest)) = split_block(remaining) else {
            break;
        };
        remaining = rest;

        if prelude.starts_with('@') {
            let lower = prelude.to_lowercase();
            let keyword = lower
                .split(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("")
                .to_string();
            let cond = prelude
                .get(keyword.len()..)
                .unwrap_or("")
                .trim()
                .to_string();
            match keyword.as_str() {
                "@keyframes" | "@-webkit-keyframes" => {
                    if !cond.is_empty() {
                        let frames = parse_keyframes_block(&body);
                        sheet.keyframes.insert(cond, frames);
                    }
                }
                "@media" => {
                    let combined = match media {
                        Some(outer) if !cond.is_empty() => format!("{} and {}", outer, cond),
                        Some(outer) => outer.to_string(),
                        None => cond,
                    };
                    parse_rules_into(&body, Some(&combined), sheet);
                }
                // Support/layer/container blocks: everything we parse is
                // "supported", so the inner rules apply unconditionally.
                "@supports" | "@layer" | "@container" | "@scope" | "@document" => {
                    parse_rules_into(&body, media, sheet);
                }
                "@font-face" => {
                    if let Some(face) = parse_font_face(&body) {
                        sheet.font_faces.push(face);
                    }
                }
                // @import, @page, … are ignored.
                _ => {}
            }
            continue;
        }

        let (selectors, pseudo) = parse_selector_list_with_pseudo(&prelude);
        let declarations_text = strip_css_comments(&body);
        let declarations = parse_declarations(&declarations_text);
        if selectors.is_empty() || declarations.is_empty() {
            continue;
        }
        sheet.rules.push(StyleRule {
            selectors,
            declarations,
            media: media.map(|m| m.to_string()),
            pseudo,
        });
    }
}

/// Parse the declarations of an `@font-face` block.
fn parse_font_face(body: &str) -> Option<FontFaceRule> {
    let declarations = parse_declarations(&strip_css_comments(body));
    let mut face = FontFaceRule::default();
    for declaration in declarations {
        let value = match &declaration.value {
            DeclarationValue::String(s) => s.clone(),
            DeclarationValue::Identify(s) => s.clone(),
            DeclarationValue::Raw(s) => s.clone(),
            other => format!("{:?}", other),
        };
        match declaration.property.as_str() {
            "font-family" => {
                face.family = value
                    .trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .to_string();
            }
            "src" => face.src = value,
            "font-weight" => face.weight = value,
            "font-style" => face.style = value,
            _ => {}
        }
    }
    if face.family.is_empty() || face.src.is_empty() {
        return None;
    }
    Some(face)
}

/// Split a trailing pseudo-element off a selector.
fn strip_pseudo_element(sel: &str) -> (String, Option<String>) {
    let s = sel.trim();
    if let Some(idx) = s.rfind("::") {
        let name = s[idx + 2..].trim().to_lowercase();
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return (s[..idx].trim().to_string(), Some(name));
        }
    }
    // Legacy single-colon pseudo-elements.
    if let Some(idx) = s.rfind(':') {
        let name = s[idx + 1..].trim().to_lowercase();
        if matches!(
            name.as_str(),
            "before"
                | "after"
                | "first-line"
                | "first-letter"
                | "marker"
                | "placeholder"
                | "selection"
                | "backdrop"
        ) {
            return (s[..idx].trim().to_string(), Some(name));
        }
    }
    (s.to_string(), None)
}

/// Parse a selector list, separating any pseudo-element target.
fn parse_selector_list_with_pseudo(text: &str) -> (Vec<Selector>, Option<String>) {
    let mut selectors = Vec::new();
    let mut pseudo: Option<String> = None;
    for part in split_top_level(text, ',') {
        let (base, p) = strip_pseudo_element(part.trim());
        if let Some(p) = p {
            if pseudo.is_none() {
                pseudo = Some(p);
            }
        }
        let base = if base.trim().is_empty() {
            "*".to_string()
        } else {
            base
        };
        if let Some(sel) = parse_selector(&base) {
            selectors.push(sel);
        }
    }
    (selectors, pseudo)
}

impl StyleSheet {
    /// Clone this sheet keeping only the rules whose media query matches.
    pub fn filter_media(&self, env: &MediaEnv) -> StyleSheet {
        let rules = self
            .rules
            .iter()
            .filter(|rule| match &rule.media {
                Some(query) => media_matches(query, env),
                None => true,
            })
            .cloned()
            .collect();
        StyleSheet {
            rules,
            keyframes: self.keyframes.clone(),
            font_faces: self.font_faces.clone(),
        }
    }

    /// True when the sheet contains a rule for `pseudo` (e.g. "before").
    pub fn has_pseudo_rules(&self, pseudo: &str) -> bool {
        self.rules
            .iter()
            .any(|r| r.pseudo.as_deref() == Some(pseudo))
    }
}

/// Parse the body of an @keyframes block: `from { … } 50% { … } to { … }`.
fn parse_keyframes_block(body: &str) -> Vec<Keyframe> {
    let mut frames = Vec::new();
    let mut remaining = body;

    while !remaining.trim().is_empty() {
        remaining = remaining.trim_start();
        if remaining.is_empty() {
            break;
        }
        // Skip stray comments between frames.
        if remaining.starts_with("/*") {
            match remaining.find("*/") {
                Some(end) => {
                    remaining = &remaining[end + 2..];
                    continue;
                }
                None => break,
            }
        }
        let Some(brace) = remaining.find('{') else {
            break;
        };
        let selector = remaining[..brace].trim().to_string();
        let Some(close_rel) = remaining[brace..].find('}') else {
            break;
        };
        let declarations_text = strip_css_comments(&remaining[brace + 1..brace + close_rel]);
        remaining = &remaining[brace + close_rel + 1..];

        let declarations = parse_declarations(&declarations_text);
        if !declarations.is_empty() {
            frames.push(Keyframe {
                selector,
                declarations,
            });
        }
    }

    frames.sort_by(|a, b| {
        keyframe_progress(&a.selector).total_cmp(&keyframe_progress(&b.selector))
    });
    frames
}

/// Convert a keyframe selector ("from", "to", "50%") into a 0.0–1.0 progress value.
pub fn keyframe_progress(selector: &str) -> f32 {
    let s = selector.trim().to_lowercase();
    match s.as_str() {
        "from" => 0.0,
        "to" => 1.0,
        _ => s
            .strip_suffix('%')
            .and_then(|n| n.trim().parse::<f32>().ok())
            .map(|n| (n / 100.0).clamp(0.0, 1.0))
            .unwrap_or(0.0),
    }
}

/// Remove /* … */ comments from a declaration block.
fn strip_css_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start..].find("*/") {
            Some(end) => rest = &rest[start + end + 2..],
            None => {
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parse a comma-separated list of selectors.
fn parse_selector_list(s: &str) -> Vec<Selector> {
    split_top_level(s, ',')
        .into_iter()
        .filter_map(|sel| parse_selector(sel.trim()))
        .collect()
}

/// Parse a comma-separated selector list from a caller-supplied string.
/// Returns an empty vector when no selector can be parsed.
pub fn parse_selector_list_str(s: &str) -> Vec<Selector> {
    parse_selector_list(s)
}

/// Parse a single selector string.
fn parse_selector(s: &str) -> Option<Selector> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    // Check for combinators (descendant, child, sibling)
    // We need to split on combinators at the top level (not inside [] or ())
    let parts = split_on_combinators(s);
    if parts.len() > 1 {
        return parse_complex_selector(&parts);
    }

    // Simple or compound selector
    parse_compound_selector(s).map(Selector::Compound)
}

/// Split a selector on combinators: >, +, ~, and whitespace (descendant).
/// Returns (selector, combinator, selector, combinator, ...)
enum CombinatorPart {
    Selector(String),
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

fn split_on_combinators(s: &str) -> Vec<CombinatorPart> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_brackets = 0;
    let mut in_parens = 0;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '[' => {
                in_brackets += 1;
                current.push(c);
            }
            ']' => {
                in_brackets -= 1;
                current.push(c);
            }
            '(' => {
                in_parens += 1;
                current.push(c);
            }
            ')' => {
                in_parens -= 1;
                current.push(c);
            }
            '>' | '+' | '~' if in_brackets == 0 && in_parens == 0 => {
                if !current.trim().is_empty() {
                    parts.push(CombinatorPart::Selector(current.trim().to_string()));
                    current.clear();
                }
                let comb = match c {
                    '>' => CombinatorPart::Child,
                    '+' => CombinatorPart::AdjacentSibling,
                    '~' => CombinatorPart::GeneralSibling,
                    _ => unreachable!(),
                };
                parts.push(comb);
            }
            ' ' | '\t' | '\n' if in_brackets == 0 && in_parens == 0 => {
                if !current.trim().is_empty() {
                    // Look ahead: if next non-whitespace is a combinator, don't add descendant
                    let mut j = i + 1;
                    while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                        j += 1;
                    }
                    if j < chars.len() && (chars[j] == '>' || chars[j] == '+' || chars[j] == '~') {
                        // Skip whitespace, combinator will be handled next
                    } else {
                        parts.push(CombinatorPart::Selector(current.trim().to_string()));
                        current.clear();
                        parts.push(CombinatorPart::Descendant);
                    }
                }
            }
            _ => current.push(c),
        }
        i += 1;
    }

    if !current.trim().is_empty() {
        parts.push(CombinatorPart::Selector(current.trim().to_string()));
    }

    parts
}

fn parse_complex_selector(parts: &[CombinatorPart]) -> Option<Selector> {
    if parts.is_empty() {
        return None;
    }

    // Build left-associative tree
    let mut result: Option<Selector> = None;
    let mut i = 0;

    while i < parts.len() {
        if let CombinatorPart::Selector(sel_str) = &parts[i] {
            let sel = parse_compound_selector(sel_str).map(Selector::Compound)?;
            result = Some(match result {
                None => sel,
                Some(prev) => {
                    // Look at the combinator that preceded this selector
                    // (it would be at i-1 if i > 0)
                    if i > 0 {
                        match &parts[i - 1] {
                            CombinatorPart::Descendant => {
                                Selector::Descendant(Box::new(prev), Box::new(sel))
                            }
                            CombinatorPart::Child => {
                                Selector::Child(Box::new(prev), Box::new(sel))
                            }
                            CombinatorPart::AdjacentSibling => {
                                Selector::AdjacentSibling(Box::new(prev), Box::new(sel))
                            }
                            CombinatorPart::GeneralSibling => {
                                Selector::GeneralSibling(Box::new(prev), Box::new(sel))
                            }
                            CombinatorPart::Selector(_) => prev, // shouldn't happen
                        }
                    } else {
                        prev
                    }
                }
            });
        }
        i += 1;
    }

    result
}

/// Parse a compound selector like `div.class#id[attr=value]:hover`.
fn parse_compound_selector(s: &str) -> Option<Vec<SimpleSelector>> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    let mut selectors = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' => {
                selectors.push(SimpleSelector::Universal);
                i += 1;
            }
            '.' => {
                i += 1;
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '-' || chars[i] == '_')
                {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let class: String = chars[start..i].iter().collect();
                selectors.push(SimpleSelector::Class(class));
            }
            '#' => {
                i += 1;
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '-' || chars[i] == '_')
                {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let id: String = chars[start..i].iter().collect();
                selectors.push(SimpleSelector::Id(id));
            }
            '[' => {
                // Attribute selector — find matching ]
                let mut depth = 1;
                let start = i + 1;
                i += 1;
                while i < chars.len() && depth > 0 {
                    match chars[i] {
                        '[' => depth += 1,
                        ']' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                if depth != 0 {
                    return None;
                }
                let attr_content: String = chars[start..i - 1].iter().collect();
                selectors.push(parse_attribute_selector(&attr_content)?);
            }
            ':' => {
                i += 1;
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '-') {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let pseudo: String = chars[start..i].iter().collect();

                // Check for functional pseudo-classes like :not(...), :nth-child(...)
                if i < chars.len() && chars[i] == '(' {
                    let mut depth = 1;
                    let arg_start = i + 1;
                    i += 1;
                    while i < chars.len() && depth > 0 {
                        match chars[i] {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                    if depth != 0 {
                        return None;
                    }
                    let arg: String = chars[arg_start..i - 1].iter().collect();
                    match pseudo.as_str() {
                        "not" => {
                            for part in split_top_level(&arg, ',') {
                                let part = part.trim();
                                if part.is_empty() {
                                    continue;
                                }
                                let inner = parse_compound_selector(part)?;
                                if inner.len() == 1 {
                                    selectors.push(SimpleSelector::Not(Box::new(
                                        inner.into_iter().next().unwrap(),
                                    )));
                                } else {
                                    selectors.push(SimpleSelector::Not(Box::new(
                                        SimpleSelector::Is(vec![inner]),
                                    )));
                                }
                            }
                        }
                        "is" | "where" | "matches" | "any" => {
                            let mut groups = Vec::new();
                            for part in split_top_level(&arg, ',') {
                                let part = part.trim();
                                if part.is_empty() {
                                    continue;
                                }
                                if let Some(group) = parse_compound_selector(part) {
                                    groups.push(group);
                                }
                            }
                            if groups.is_empty() {
                                return None;
                            }
                            if pseudo == "where" {
                                selectors.push(SimpleSelector::Where(groups));
                            } else {
                                selectors.push(SimpleSelector::Is(groups));
                            }
                        }
                        "has" => {
                            let mut inners = Vec::new();
                            for part in split_top_level(&arg, ',') {
                                let part = part.trim();
                                if part.is_empty() || part.starts_with('>') {
                                    continue;
                                }
                                if let Some(inner) = parse_selector(part) {
                                    inners.push(inner);
                                }
                            }
                            if inners.is_empty() {
                                return None;
                            }
                            selectors.push(SimpleSelector::Has(inners));
                        }
                        "nth-child" => {
                            selectors.push(SimpleSelector::NthChild(parse_nth(&arg)?));
                        }
                        "nth-last-child" => {
                            selectors.push(SimpleSelector::NthLastChild(parse_nth(&arg)?));
                        }
                        "nth-of-type" => {
                            selectors.push(SimpleSelector::NthOfType(parse_nth(&arg)?));
                        }
                        _ => {
                            selectors.push(SimpleSelector::PseudoClass(format!(
                                "{}({})",
                                pseudo, arg
                            )));
                        }
                    }
                } else {
                    match pseudo.as_str() {
                        "first-child" => selectors.push(SimpleSelector::FirstChild),
                        "last-child" => selectors.push(SimpleSelector::LastChild),
                        "only-child" => {
                            selectors.push(SimpleSelector::FirstChild);
                            selectors.push(SimpleSelector::LastChild);
                        }
                        "first-of-type" => selectors.push(SimpleSelector::FirstOfType),
                        "last-of-type" => selectors.push(SimpleSelector::LastOfType),
                        "only-of-type" => {
                            selectors.push(SimpleSelector::FirstOfType);
                            selectors.push(SimpleSelector::LastOfType);
                        }
                        "empty" => selectors.push(SimpleSelector::Empty),
                        "root" => selectors.push(SimpleSelector::Type("html".to_string())),
                        _ => selectors.push(SimpleSelector::PseudoClass(pseudo)),
                    }
                }
            }
            c if c.is_alphanumeric() || c == '-' || c == '_' => {
                // Type selector
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '-' || chars[i] == '_')
                {
                    i += 1;
                }
                let tag: String = chars[start..i].iter().collect();
                selectors.push(SimpleSelector::Type(tag.to_lowercase()));
            }
            _ => {
                i += 1; // Skip unknown characters
            }
        }
    }

    if selectors.is_empty() {
        None
    } else {
        Some(selectors)
    }
}

fn parse_attribute_selector(content: &str) -> Option<SimpleSelector> {
    let content = content.trim();
    // Check for operators (longest match first so `~=` is not read as `=`)
    for (op, constructor) in [
        ("~=", SimpleSelector::AttributeIncludes as fn(String, String) -> SimpleSelector),
        ("^=", SimpleSelector::AttributeStartsWith),
        ("$=", SimpleSelector::AttributeEndsWith),
        ("*=", SimpleSelector::AttributeSubstring),
        ("|=", SimpleSelector::AttributeDashEquals),
        ("=", SimpleSelector::AttributeEquals),
    ] {
        if let Some(pos) = content.find(op) {
            let name = content[..pos].trim().to_string();
            let mut value = content[pos + op.len()..].trim().to_string();
            // Strip quotes
            if (value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\''))
            {
                value = value[1..value.len() - 1].to_string();
            }
            return Some(constructor(name, value));
        }
    }
    // Just presence
    Some(SimpleSelector::AttributePresent(content.to_string()))
}

fn parse_nth(s: &str) -> Option<Nth> {
    let s = s.trim().to_lowercase().replace(' ', "");
    match s.as_str() {
        "odd" => Some(Nth::Odd),
        "even" => Some(Nth::Even),
        _ => {
            // Parse an+b
            if let Some(pos) = s.find('n') {
                let a_part = &s[..pos];
                let b_part = &s[pos + 1..];
                let a = match a_part {
                    "" | "+" => 1,
                    "-" => -1,
                    _ => a_part.parse().ok()?,
                };
                let b = if b_part.is_empty() {
                    0
                } else {
                    b_part.parse().ok()?
                };
                Some(Nth::AnPlusB { a, b })
            } else {
                // Just a number
                let b: i32 = s.parse().ok()?;
                Some(Nth::AnPlusB { a: 0, b })
            }
        }
    }
}

/// Parse a block of declarations: `prop: value; prop2: value2;`
fn parse_declarations(s: &str) -> Vec<Declaration> {
    let mut declarations = Vec::new();

    for decl_str in split_top_level(s, ';') {
        let decl_str = decl_str.trim();
        if decl_str.is_empty() {
            continue;
        }

        let Some(colon_pos) = decl_str.find(':') else {
            continue;
        };
        let property = decl_str[..colon_pos].trim().to_lowercase();
        let mut value_str = decl_str[colon_pos + 1..].trim();

        // Check for !important
        let important = value_str.to_lowercase().ends_with("!important");
        if important {
            value_str = value_str[..value_str.len() - "!important".len()].trim();
        }

        // Handle CSS variables: --custom-prop: value
        if property.starts_with("--") {
            declarations.push(Declaration {
                property,
                value: DeclarationValue::Raw(value_str.to_string()),
                important,
            });
            continue;
        }

        let value = parse_declaration_value(value_str);
        declarations.push(Declaration {
            property,
            value,
            important,
        });
    }

    declarations
}

/// Parse a single declaration value.
pub fn parse_declaration_value(s: &str) -> DeclarationValue {
    let s = s.trim();

    // CSS variable reference: var(--name) or var(--name, fallback)
    if s.starts_with("var(") {
        if let Some(end) = s.rfind(')') {
            // Keep the full inner text so the fallback survives; the resolver
            // splits on the first comma.
            return DeclarationValue::Variable(s[4..end].trim().to_string());
        }
    }

    // Color
    if let Some(color) = Color::parse(s) {
        return DeclarationValue::Color(color);
    }

    // Transform
    if s.contains('(') && (s.starts_with("translate")
        || s.starts_with("scale")
        || s.starts_with("rotate")
        || s.starts_with("skew")
        || s.starts_with("matrix")
        || s == "none")
    {
        if let Some(t) = Transform::parse(s) {
            return DeclarationValue::Transform(t);
        }
    }

    // Length (single) — checked before Time so the unitless zero in mixed
    // value lists (shadows) stays a length and round-trips as "0px".
    if let Some(len) = Length::parse(s) {
        return DeclarationValue::Length(len);
    }

    // Time
    if let Some(time) = Time::parse(s) {
        return DeclarationValue::Time(time);
    }

    // Number
    if let Ok(n) = s.parse::<f32>() {
        return DeclarationValue::Number(n);
    }

    // Boolean-ish / identifier
    let lower = s.to_lowercase();
    if lower == "true" {
        return DeclarationValue::Bool(true);
    }
    if lower == "false" {
        return DeclarationValue::Bool(false);
    }

    // Check if it's a space-separated list of values
    let parts = split_top_level(s, ' ');
    if parts.len() > 1 {
        let values: Vec<DeclarationValue> = parts
            .iter()
            .map(|p| parse_declaration_value(p))
            .collect();
        // Check if all are lengths (for things like margin, padding)
        if values.iter().all(|v| matches!(v, DeclarationValue::Length(_))) {
            match values.len() {
                2 => {
                    if let (
                        DeclarationValue::Length(a),
                        DeclarationValue::Length(b),
                    ) = (&values[0], &values[1])
                    {
                        return DeclarationValue::LengthPair(a.clone(), b.clone());
                    }
                }
                4 => {
                    if let [
                        DeclarationValue::Length(a),
                        DeclarationValue::Length(b),
                        DeclarationValue::Length(c),
                        DeclarationValue::Length(d),
                    ] = &values[..]
                    {
                        return DeclarationValue::LengthQuad(a.clone(), b.clone(), c.clone(), d.clone());
                    }
                }
                _ => {}
            }
        }
        return DeclarationValue::List(values);
    }

    // Quoted string
    if (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')) {
        return DeclarationValue::String(s[1..s.len() - 1].to_string());
    }

    // Identifier (e.g., flex, block, pointer)
    if s.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return DeclarationValue::Identify(s.to_string());
    }

    // Raw fallback
    DeclarationValue::Raw(s.to_string())
}

/// Split a string by a delimiter, but not inside brackets, parens, or quotes.
pub(crate) fn split_top_level(s: &str, delimiter: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut bracket_depth = 0;
    let mut paren_depth = 0;
    let mut in_quote: Option<char> = None;

    for c in s.chars() {
        match c {
            '"' | '\'' => {
                if in_quote == Some(c) {
                    in_quote = None;
                } else if in_quote.is_none() {
                    in_quote = Some(c);
                }
                current.push(c);
            }
            '[' if in_quote.is_none() => {
                bracket_depth += 1;
                current.push(c);
            }
            ']' if in_quote.is_none() => {
                bracket_depth -= 1;
                current.push(c);
            }
            '(' if in_quote.is_none() => {
                paren_depth += 1;
                current.push(c);
            }
            ')' if in_quote.is_none() => {
                paren_depth -= 1;
                current.push(c);
            }
            c if c == delimiter && bracket_depth == 0 && paren_depth == 0 && in_quote.is_none() => {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(c),
        }
    }

    if !current.trim().is_empty() {
        parts.push(current.trim().to_string());
    }

    parts
}

impl StyleSheet {
    /// Parse a stylesheet from a string.
    pub fn parse(css: &str) -> StyleSheet {
        parse_stylesheet(css)
    }

    /// Parse a stylesheet from a file.
    pub fn from_file(path: &str) -> anyhow::Result<StyleSheet> {
        let css = std::fs::read_to_string(path)?;
        Ok(parse_stylesheet(&css))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic_rule() {
        let sheet = StyleSheet::parse(".box { color: red; width: 100px; }");
        assert_eq!(sheet.rules.len(), 1);
        let rule = &sheet.rules[0];
        assert_eq!(rule.selectors.len(), 1);
        assert_eq!(rule.declarations.len(), 2);
        assert_eq!(rule.declarations[0].property, "color");
        assert_eq!(rule.declarations[1].property, "width");
    }

    #[test]
    fn parse_with_comments_and_important() {
        let sheet = StyleSheet::parse(
            "/* leading comment */
             a { /* inner */ color: red !important; margin: 0 auto; }",
        );
        assert_eq!(sheet.rules.len(), 1);
        let decls = &sheet.rules[0].declarations;
        assert_eq!(decls.len(), 2);
        assert!(decls[0].important);
        assert!(!decls[1].important);
        assert_eq!(decls[1].property, "margin");
    }

    #[test]
    fn selector_types() {
        let selectors = parse_selector_list_str("#id, .cls, div, .a.b, div > p, [href], [lang|=en]");
        assert_eq!(selectors.len(), 7);
    }

    #[test]
    fn attribute_operators() {
        let s = parse_selector_list_str("[data-x~='a b']").pop().unwrap();
        let Selector::Compound(items) = s else { panic!("compound") };
        assert!(matches!(
            items[0],
            SimpleSelector::AttributeIncludes(ref n, _) if n == "data-x"
        ));

        let s = parse_selector_list_str("[lang|=en]").pop().unwrap();
        let Selector::Compound(items) = s else { panic!("compound") };
        assert!(matches!(items[0], SimpleSelector::AttributeDashEquals(..)));

        // |= must not be misread as =
        let s = parse_selector_list_str("[a=b]").pop().unwrap();
        let Selector::Compound(items) = s else { panic!("compound") };
        assert!(matches!(items[0], SimpleSelector::AttributeEquals(..)));
    }

    #[test]
    fn nth_expressions() {
        let nth = |s: &str| {
            parse_selector_list_str(&format!(":nth-child({})", s))
                .pop()
                .map(|sel| match sel {
                    Selector::Compound(items) => match items[0] {
                        SimpleSelector::NthChild(ref n) => n.clone(),
                        ref other => panic!("expected nth, got {:?}", other),
                    },
                    other => panic!("expected compound, got {:?}", other),
                })
        };
        assert_eq!(nth("odd"), Some(Nth::Odd));
        assert_eq!(nth("even"), Some(Nth::Even));
        assert_eq!(nth("2n+1"), Some(Nth::AnPlusB { a: 2, b: 1 }));
        assert_eq!(nth("-n+3"), Some(Nth::AnPlusB { a: -1, b: 3 }));
        assert_eq!(nth("5"), Some(Nth::AnPlusB { a: 0, b: 5 }));

        assert!(Nth::AnPlusB { a: 2, b: 1 }.matches(0)); // 1st = 2*0+1
        assert!(!Nth::AnPlusB { a: 2, b: 1 }.matches(1)); // 2nd
        assert!(Nth::AnPlusB { a: 2, b: 1 }.matches(2)); // 3rd
        assert!(Nth::AnPlusB { a: -1, b: 3 }.matches(0));
        assert!(Nth::AnPlusB { a: -1, b: 3 }.matches(2));
        assert!(!Nth::AnPlusB { a: -1, b: 3 }.matches(3));
    }

    #[test]
    fn var_reference_keeps_fallback() {
        let v = parse_declaration_value("var(--missing, #ff0000)");
        // The fallback must survive so the resolver can use it.
        assert_eq!(
            v,
            DeclarationValue::Variable("--missing, #ff0000".to_string())
        );
    }

    #[test]
    fn keyframes_are_parsed() {
        let sheet = StyleSheet::parse(
            "@keyframes pulse {
                from { background-color: #0f3460; }
                50% { background-color: #123456; }
                to { background-color: #e94560; }
            }
            .x { color: red; }",
        );
        assert_eq!(sheet.rules.len(), 1, "regular rule still parsed");
        let frames = sheet.keyframes.get("pulse").expect("keyframes recorded");
        assert_eq!(frames.len(), 3);
        // Sorted by progress.
        assert_eq!(keyframe_progress(&frames[0].selector), 0.0);
        assert_eq!(keyframe_progress(&frames[2].selector), 1.0);
        assert_eq!(frames[1].declarations[0].property, "background-color");
    }

    #[test]
    fn keyframe_progress_conversion() {
        assert_eq!(keyframe_progress("from"), 0.0);
        assert_eq!(keyframe_progress("to"), 1.0);
        assert_eq!(keyframe_progress("50%"), 0.5);
        assert_eq!(keyframe_progress("12.5%"), 0.125);
    }

    #[test]
    fn at_media_rules_are_skipped_without_breaking_parsing() {
        let sheet = StyleSheet::parse(
            "@media screen { .a { color: red; } }
             .b { color: blue; }",
        );
        // .b must survive the @media skip.
        let found_b = sheet.rules.iter().any(|r| {
            r.selectors.iter().any(|s| {
                matches!(s, Selector::Compound(items)
                    if items.iter().any(|i| matches!(i, SimpleSelector::Class(c) if c == "b")))
            })
        });
        assert!(found_b, ".b rule must survive the @media block: {:?}", sheet.rules);
    }

    #[test]
    fn raw_values_parse() {
        // url() values fall through to Raw but are still usable as strings.
        let v = parse_declaration_value("url(images/bg.png)");
        assert_eq!(v.as_string(), Some("url(images/bg.png)"));
    }

    #[test]
    fn multiple_declarations_same_property() {
        let sheet = StyleSheet::parse("a { color: red; color: blue; }");
        let rule = &sheet.rules[0];
        assert_eq!(rule.declarations.len(), 2);
        // Source order: the later value is the one that wins when applied.
        assert!(matches!(
            rule.declarations[1].value,
            DeclarationValue::Color(c) if c == Color::BLUE
        ));
    }
}
