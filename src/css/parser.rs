// CSS parser — parses stylesheets into rules with selectors and declarations.

use std::collections::HashMap;

use crate::css::values::{Color, Easing, Length, Time, Transform};

/// A parsed CSS stylesheet.
#[derive(Debug, Clone, Default)]
pub struct StyleSheet {
    pub rules: Vec<StyleRule>,
}

/// A single CSS rule: selectors + declarations.
#[derive(Debug, Clone)]
pub struct StyleRule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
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
    FirstChild,
    LastChild,
    NthChild(Nth),
    Not(Box<SimpleSelector>),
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
#[derive(Debug, Clone)]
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
            DeclarationValue::Length(l) => Some(*l),
            _ => None,
        }
    }

    pub fn as_string(&self) -> Option<&str> {
        match self {
            DeclarationValue::String(s) => Some(s),
            DeclarationValue::Identify(s) => Some(s),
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
    let mut rules = Vec::new();
    let mut remaining = css;

    while !remaining.trim().is_empty() {
        remaining = remaining.trim_start();
        if remaining.is_empty() {
            break;
        }

        // Skip comments
        if remaining.starts_with("/*") {
            if let Some(end) = remaining.find("*/") {
                remaining = &remaining[end + 2..];
                continue;
            } else {
                break;
            }
        }

        // Find the next rule: either @rule or selector { ... }
        if remaining.starts_with('@') {
            // At-rule — skip for now (we handle @media, @keyframes separately)
            if let Some(brace) = remaining.find('{') {
                if let Some(close) = remaining[brace..].find('}') {
                    remaining = &remaining[brace + close + 1..];
                    continue;
                }
            }
            break;
        }

        // Find the opening brace
        let Some(brace_pos) = remaining.find('{') else {
            break;
        };
        let selector_text = remaining[..brace_pos].trim();

        // Find the matching closing brace (handle nested braces)
        let mut depth = 1;
        let mut close_pos = brace_pos + 1;
        for (i, c) in remaining[brace_pos + 1..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close_pos = brace_pos + 1 + i;
                        break;
                    }
                }
                _ => {}
            }
        }

        if depth != 0 {
            break; // Unbalanced braces
        }

        let declarations_text = &remaining[brace_pos + 1..close_pos];
        remaining = &remaining[close_pos + 1..];

        // Parse selectors (comma-separated)
        let selectors = parse_selector_list(selector_text);

        // Parse declarations
        let declarations = parse_declarations(declarations_text);

        if !selectors.is_empty() && !declarations.is_empty() {
            rules.push(StyleRule {
                selectors,
                declarations,
            });
        }
    }

    StyleSheet { rules }
}

/// Parse a comma-separated list of selectors.
fn parse_selector_list(s: &str) -> Vec<Selector> {
    split_top_level(s, ',')
        .into_iter()
        .filter_map(|sel| parse_selector(sel.trim()))
        .collect()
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
        match &parts[i] {
            CombinatorPart::Selector(sel_str) => {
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
            _ => {}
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
                            let inner = parse_compound_selector(arg.trim())?;
                            if inner.len() == 1 {
                                selectors.push(SimpleSelector::Not(Box::new(
                                    inner.into_iter().next().unwrap(),
                                )));
                            } else {
                                return None;
                            }
                        }
                        "nth-child" => {
                            selectors.push(SimpleSelector::NthChild(parse_nth(&arg)?));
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
    // Check for operators
    for (op, constructor) in [
        ("~=", SimpleSelector::AttributeIncludes as fn(String, String) -> SimpleSelector),
        ("^=", SimpleSelector::AttributeStartsWith),
        ("$=", SimpleSelector::AttributeEndsWith),
        ("*=", SimpleSelector::AttributeSubstring),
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

        // Skip comments
        if decl_str.starts_with("/*") {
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
            let inner = &s[4..end];
            let parts: Vec<&str> = inner.splitn(2, ',').collect();
            let var_name = parts[0].trim().to_string();
            return DeclarationValue::Variable(var_name);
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

    // Time
    if let Some(time) = Time::parse(s) {
        return DeclarationValue::Time(time);
    }

    // Length (single)
    if let Some(len) = Length::parse(s) {
        return DeclarationValue::Length(len);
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
                        return DeclarationValue::LengthPair(*a, *b);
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
                        return DeclarationValue::LengthQuad(*a, *b, *c, *d);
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
fn split_top_level(s: &str, delimiter: char) -> Vec<String> {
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
