// CSS value types — colors, lengths, angles, times, etc.

use std::fmt;

/// A CSS color value (supports hex, rgb, rgba, hsl, named colors).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32, // 0.0 to 1.0
}

impl Color {
    pub const TRANSPARENT: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0.0,
    };
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const RED: Color = Color::rgb(255, 0, 0);
    pub const GREEN: Color = Color::rgb(0, 128, 0);
    pub const BLUE: Color = Color::rgb(0, 0, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 1.0 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
        Color { r, g, b, a }
    }

    pub fn to_sdl2_color(&self) -> sdl2::pixels::Color {
        sdl2::pixels::Color::RGBA(self.r, self.g, self.b, (self.a * 255.0) as u8)
    }

    /// Parse a CSS color string (hex, rgb(), rgba(), hsl(), named colors).
    pub fn parse(s: &str) -> Option<Color> {
        let s = s.trim().to_lowercase();

        // Hex colors
        if let Some(hex) = s.strip_prefix('#') {
            return parse_hex_color(hex);
        }

        // rgb() / rgba()
        if s.starts_with("rgb") {
            return parse_rgb_color(&s);
        }

        // hsl() / hsla()
        if s.starts_with("hsl") {
            return parse_hsl_color(&s);
        }

        // Named colors
        named_color(&s)
    }
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    match hex.len() {
        3 => {
            // #rgb
            let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
            Some(Color::rgb(r, g, b))
        }
        4 => {
            // #rgba
            let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
            let a = u8::from_str_radix(&hex[3..4].repeat(2), 16).ok()?;
            Some(Color::rgba(r, g, b, a as f32 / 255.0))
        }
        6 => {
            // #rrggbb
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::rgb(r, g, b))
        }
        8 => {
            // #rrggbbaa
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Color::rgba(r, g, b, a as f32 / 255.0))
        }
        _ => None,
    }
}

fn parse_rgb_color(s: &str) -> Option<Color> {
    let is_rgba = s.starts_with("rgba");
    let start = if is_rgba { 5 } else { 4 };
    let end = s.rfind(')')?;
    let inner = &s[start..end];
    let parts: Vec<&str> = inner
        .split([',', ' '])
        .filter(|p| !p.is_empty())
        .collect();

    if parts.len() < 3 {
        return None;
    }

    // Channels may be percentages (`rgb(100%, 0%, 50%)`).
    let channel = |p: &str| -> Option<u8> {
        let p = p.trim();
        if let Some(pct) = p.strip_suffix('%') {
            let v: f32 = pct.trim().parse().ok()?;
            Some((v.clamp(0.0, 100.0) * 255.0 / 100.0).round() as u8)
        } else {
            p.parse().ok()
        }
    };
    let r: u8 = channel(parts[0])?;
    let g: u8 = channel(parts[1])?;
    let b: u8 = channel(parts[2])?;

    if is_rgba && parts.len() >= 4 {
        let a_raw = parts[3].trim();
        let a: f32 = if let Some(pct) = a_raw.strip_suffix('%') {
            pct.trim().parse::<f32>().ok()? / 100.0
        } else {
            a_raw.parse().ok()?
        };
        Some(Color::rgba(r, g, b, a.clamp(0.0, 1.0)))
    } else {
        Some(Color::rgb(r, g, b))
    }
}

fn parse_hsl_color(s: &str) -> Option<Color> {
    let is_hsla = s.starts_with("hsla");
    let start = if is_hsla { 5 } else { 4 };
    let end = s.rfind(')')?;
    let inner = &s[start..end];
    let parts: Vec<&str> = inner
        .split([',', ' '])
        .filter(|p| !p.is_empty())
        .collect();

    if parts.len() < 3 {
        return None;
    }

    let h: f32 = parts[0].trim().trim_end_matches("deg").parse::<f32>().ok()?;
    let s_val: f32 = parts[1].trim().trim_end_matches('%').parse::<f32>().ok()? / 100.0;
    let l: f32 = parts[2].trim().trim_end_matches('%').parse::<f32>().ok()? / 100.0;

    let a = if is_hsla && parts.len() >= 4 {
        parts[3].trim().parse().ok()?
    } else {
        1.0
    };

    Some(hsl_to_rgb(h, s_val.clamp(0.0, 1.0), l.clamp(0.0, 1.0), a))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32, a: f32) -> Color {
    let h = h.rem_euclid(360.0) / 360.0;
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        (
            hue_to_rgb(p, q, h + 1.0 / 3.0),
            hue_to_rgb(p, q, h),
            hue_to_rgb(p, q, h - 1.0 / 3.0),
        )
    };
    Color::rgba(
        (r * 255.0) as u8,
        (g * 255.0) as u8,
        (b * 255.0) as u8,
        a,
    )
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 1.0 / 2.0 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn named_color(name: &str) -> Option<Color> {
    Some(match name {
        "transparent" => Color::TRANSPARENT,
        "black" => Color::BLACK,
        "white" => Color::WHITE,
        "red" => Color::RED,
        "green" => Color::GREEN,
        "blue" => Color::BLUE,
        "yellow" => Color::rgb(255, 255, 0),
        "cyan" | "aqua" => Color::rgb(0, 255, 255),
        "magenta" | "fuchsia" => Color::rgb(255, 0, 255),
        "gray" | "grey" => Color::rgb(128, 128, 128),
        "orange" => Color::rgb(255, 165, 0),
        "purple" => Color::rgb(128, 0, 128),
        "pink" => Color::rgb(255, 192, 203),
        "brown" => Color::rgb(165, 42, 42),
        "gold" => Color::rgb(255, 215, 0),
        "indigo" => Color::rgb(75, 0, 130),
        "violet" => Color::rgb(238, 130, 238),
        "coral" => Color::rgb(255, 127, 80),
        "salmon" => Color::rgb(250, 128, 114),
        "khaki" => Color::rgb(240, 230, 140),
        "turquoise" => Color::rgb(64, 224, 208),
        "teal" => Color::rgb(0, 128, 128),
        "navy" => Color::rgb(0, 0, 128),
        "maroon" => Color::rgb(128, 0, 0),
        "olive" => Color::rgb(128, 128, 0),
        "lime" => Color::rgb(0, 255, 0),
        "silver" => Color::rgb(192, 192, 192),
        "beige" => Color::rgb(245, 245, 220),
        "ivory" => Color::rgb(255, 255, 240),
        "lavender" => Color::rgb(230, 230, 250),
        "tan" => Color::rgb(210, 180, 140),
        "tomato" => Color::rgb(255, 99, 71),
        "orchid" => Color::rgb(218, 112, 214),
        "plum" => Color::rgb(221, 160, 221),
        "crimson" => Color::rgb(220, 20, 60),
        "snow" => Color::rgb(255, 250, 250),
        "honeydew" => Color::rgb(240, 255, 240),
        "azure" => Color::rgb(240, 255, 255),
        "aliceblue" => Color::rgb(240, 248, 255),
        "ghostwhite" => Color::rgb(248, 248, 255),
        "whitesmoke" => Color::rgb(245, 245, 245),
        "gainsboro" => Color::rgb(220, 220, 220),
        "floralwhite" => Color::rgb(255, 250, 240),
        "oldlace" => Color::rgb(253, 245, 230),
        "linen" => Color::rgb(250, 240, 230),
        "antiquewhite" => Color::rgb(250, 235, 215),
        "papayawhip" => Color::rgb(255, 239, 213),
        "blanchedalmond" => Color::rgb(255, 235, 205),
        "bisque" => Color::rgb(255, 228, 196),
        "peachpuff" => Color::rgb(255, 218, 185),
        "navajowhite" => Color::rgb(255, 222, 173),
        "moccasin" => Color::rgb(255, 228, 181),
        "wheat" => Color::rgb(245, 222, 179),
        "burlywood" => Color::rgb(222, 184, 135),
        "sandybrown" => Color::rgb(244, 164, 96),
        "peru" => Color::rgb(205, 133, 63),
        "chocolate" => Color::rgb(210, 105, 30),
        "saddlebrown" => Color::rgb(139, 69, 19),
        "sienna" => Color::rgb(160, 82, 45),
        "darkred" => Color::rgb(139, 0, 0),
        "firebrick" => Color::rgb(178, 34, 34),
        "indianred" => Color::rgb(205, 92, 92),
        "lightcoral" => Color::rgb(240, 128, 128),
        "darksalmon" => Color::rgb(233, 150, 122),
        "lightsalmon" => Color::rgb(255, 160, 122),
        "orangered" => Color::rgb(255, 69, 0),
        "darkorange" => Color::rgb(255, 140, 0),
        "darkgoldenrod" => Color::rgb(184, 134, 11),
        "goldenrod" => Color::rgb(218, 165, 32),
        "darkkhaki" => Color::rgb(189, 183, 107),
        "olivedrab" => Color::rgb(107, 142, 35),
        "yellowgreen" => Color::rgb(154, 205, 50),
        "lawngreen" => Color::rgb(124, 252, 0),
        "chartreuse" => Color::rgb(127, 255, 0),
        "greenyellow" => Color::rgb(173, 255, 47),
        "limegreen" => Color::rgb(50, 205, 50),
        "seagreen" => Color::rgb(46, 139, 87),
        "mediumseagreen" => Color::rgb(60, 179, 113),
        "springgreen" => Color::rgb(0, 255, 127),
        "mediumspringgreen" => Color::rgb(0, 250, 154),
        "mediumaquamarine" => Color::rgb(102, 205, 170),
        "aquamarine" => Color::rgb(127, 255, 212),
        "lightseagreen" => Color::rgb(32, 178, 170),
        "mediumturquoise" => Color::rgb(72, 209, 204),
        "darkturquoise" => Color::rgb(0, 206, 209),
        "darkslategray" => Color::rgb(47, 79, 79),
        "darkslategrey" => Color::rgb(47, 79, 79),
        "cadetblue" => Color::rgb(95, 158, 160),
        "steelblue" => Color::rgb(70, 130, 180),
        "lightsteelblue" => Color::rgb(176, 196, 222),
        "lightblue" => Color::rgb(173, 216, 230),
        "powderblue" => Color::rgb(176, 224, 230),
        "skyblue" => Color::rgb(135, 206, 235),
        "lightskyblue" => Color::rgb(135, 206, 250),
        "deepskyblue" => Color::rgb(0, 191, 255),
        "dodgerblue" => Color::rgb(30, 144, 255),
        "cornflowerblue" => Color::rgb(100, 149, 237),
        "royalblue" => Color::rgb(65, 105, 225),
        "mediumblue" => Color::rgb(0, 0, 205),
        "darkblue" => Color::rgb(0, 0, 139),
        "midnightblue" => Color::rgb(25, 25, 112),
        "darkslateblue" => Color::rgb(72, 61, 139),
        "slateblue" => Color::rgb(106, 90, 205),
        "mediumslateblue" => Color::rgb(123, 104, 238),
        "mediumpurple" => Color::rgb(147, 112, 219),
        "rebeccapurple" => Color::rgb(102, 51, 153),
        "darkviolet" => Color::rgb(148, 0, 211),
        "darkorchid" => Color::rgb(153, 50, 204),
        "darkmagenta" => Color::rgb(139, 0, 139),
        "darkcyan" => Color::rgb(0, 139, 139),
        "lightgray" | "lightgrey" => Color::rgb(211, 211, 211),
        "darkgray" | "darkgrey" => Color::rgb(169, 169, 169),
        "dimgray" | "dimgrey" => Color::rgb(105, 105, 105),
        "slategray" | "slategrey" => Color::rgb(112, 128, 144),
        "lightslategray" | "lightslategrey" => Color::rgb(119, 136, 153),
        _ => return None,
    })
}

/// A CSS length value with unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CalcOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Length {
    Px(f32),
    Em(f32),
    Rem(f32),
    Percent(f32),
    Vw(f32),
    Vh(f32),
    Vmin(f32),
    Vmax(f32),
    Ch(f32),
    Calc(Box<Length>, CalcOp, Box<Length>),
    Min(Vec<Length>),
    Max(Vec<Length>),
    Clamp(Box<Length>, Box<Length>, Box<Length>),
    Auto,
    None,
}

impl Length {
    pub fn parse(s: &str) -> Option<Length> {
        let s = s.trim().to_lowercase();
        if s == "auto" {
            return Some(Length::Auto);
        }
        if s == "none" {
            return Some(Length::None);
        }
        if s == "0" {
            return Some(Length::Px(0.0));
        }

        // Math functions: calc(), min(), max(), clamp()
        if let Some(inner) = s.strip_prefix("calc(").and_then(|s| s.strip_suffix(')')) {
            return parse_calc_expr(inner);
        }
        if let Some(inner) = s.strip_prefix("min(").and_then(|s| s.strip_suffix(')')) {
            let items = split_length_args(inner);
            if !items.is_empty() {
                return Some(Length::Min(items));
            }
        }
        if let Some(inner) = s.strip_prefix("max(").and_then(|s| s.strip_suffix(')')) {
            let items = split_length_args(inner);
            if !items.is_empty() {
                return Some(Length::Max(items));
            }
        }
        if let Some(inner) = s.strip_prefix("clamp(").and_then(|s| s.strip_suffix(')')) {
            let items = split_length_args(inner);
            if items.len() == 3 {
                return Some(Length::Clamp(
                    Box::new(items[0].clone()),
                    Box::new(items[1].clone()),
                    Box::new(items[2].clone()),
                ));
            }
        }

        // Try to parse number + unit (longest suffix first)
        for (suffix, constructor) in [
            ("vmin", Length::Vmin as fn(f32) -> Length),
            ("vmax", Length::Vmax),
            ("rem", Length::Rem),
            ("px", Length::Px),
            ("em", Length::Em),
            ("vw", Length::Vw),
            ("vh", Length::Vh),
            ("ch", Length::Ch),
            ("%", Length::Percent),
        ] {
            if let Some(num_str) = s.strip_suffix(suffix) {
                if let Ok(val) = num_str.trim().parse::<f32>() {
                    return Some(constructor(val));
                }
            }
        }

        None
    }

    /// Resolve to pixels given a context (element font size, root font size,
    /// viewport, and the containing block size percentages resolve against).
    pub fn to_px(
        &self,
        font_size: f32,
        root_font_size: f32,
        viewport_width: f32,
        viewport_height: f32,
        parent_size: f32,
    ) -> f32 {
        match self {
            Length::Px(v) => *v,
            Length::Em(v) => v * font_size,
            Length::Rem(v) => v * root_font_size,
            Length::Percent(v) => parent_size * v / 100.0,
            Length::Vw(v) => viewport_width * v / 100.0,
            Length::Vh(v) => viewport_height * v / 100.0,
            Length::Vmin(v) => viewport_width.min(viewport_height) * v / 100.0,
            Length::Vmax(v) => viewport_width.max(viewport_height) * v / 100.0,
            Length::Ch(v) => v * font_size * 0.5,
            Length::Calc(a, op, b) => {
                let av = a.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size);
                let bv = b.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size);
                match op {
                    CalcOp::Add => av + bv,
                    CalcOp::Sub => av - bv,
                    CalcOp::Mul => av * bv,
                    CalcOp::Div => if bv != 0.0 { av / bv } else { 0.0 },
                }
            }
            Length::Min(items) => items.iter().map(|l| l.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size)).fold(f32::INFINITY, f32::min),
            Length::Max(items) => items.iter().map(|l| l.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size)).fold(f32::NEG_INFINITY, f32::max),
            Length::Clamp(lo, val, hi) => {
                let lo = lo.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size);
                let val = val.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size);
                let hi = hi.to_px(font_size, root_font_size, viewport_width, viewport_height, parent_size);
                val.clamp(lo.min(hi), lo.max(hi))
            }
            Length::Auto | Length::None => 0.0,
        }
    }
}

impl fmt::Display for Length {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Length::Px(v) => write!(f, "{}px", v),
            Length::Em(v) => write!(f, "{}em", v),
            Length::Rem(v) => write!(f, "{}rem", v),
            Length::Percent(v) => write!(f, "{}%", v),
            Length::Vw(v) => write!(f, "{}vw", v),
            Length::Vh(v) => write!(f, "{}vh", v),
            Length::Vmin(v) => write!(f, "{}vmin", v),
            Length::Vmax(v) => write!(f, "{}vmax", v),
            Length::Ch(v) => write!(f, "{}ch", v),
            Length::Calc(a, op, b) => write!(f, "calc({} {} {})", a, match op { CalcOp::Add => "+", CalcOp::Sub => "-", CalcOp::Mul => "*", CalcOp::Div => "/" }, b),
            Length::Min(items) => write!(f, "min({})", items.iter().map(|l| l.to_string()).collect::<Vec<_>>().join(",")),
            Length::Max(items) => write!(f, "max({})", items.iter().map(|l| l.to_string()).collect::<Vec<_>>().join(",")),
            Length::Clamp(a, b, c) => write!(f, "clamp({},{},{})", a, b, c),
            Length::Auto => write!(f, "auto"),
            Length::None => write!(f, "none"),
        }
    }
}

fn split_length_args(s: &str) -> Vec<Length> {
    let mut depth = 0i32;
    let mut start = 0;
    let mut out = Vec::new();
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                if let Some(l) = Length::parse(s[start..i].trim()) {
                    out.push(l);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if let Some(l) = Length::parse(s[start..].trim()) {
        out.push(l);
    }
    out
}

/// Parse a calc() expression supporting +, -, *, / and nested parentheses.
fn parse_calc_expr(s: &str) -> Option<Length> {
    let s = s.trim();
    // Find lowest-precedence operator at top level
    let mut depth = 0i32;
    let mut last_add = None;
    let mut last_sub = None;
    let mut last_mul = None;
    let mut last_div = None;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => match c {
                '+' => last_add = Some(i),
                '-' if i > 0 => last_sub = Some(i),
                '*' => last_mul = Some(i),
                '/' => last_div = Some(i),
                _ => {}
            },
            _ => {}
        }
    }
    if let Some(i) = last_add.or(last_sub) {
        let op = if s.as_bytes()[i] == b'+' { CalcOp::Add } else { CalcOp::Sub };
        let left = parse_calc_expr(&s[..i])?;
        let right = parse_calc_expr(&s[i + 1..])?;
        return Some(Length::Calc(Box::new(left), op, Box::new(right)));
    }
    if let Some(i) = last_mul.or(last_div) {
        let op = if s.as_bytes()[i] == b'*' { CalcOp::Mul } else { CalcOp::Div };
        let left = parse_calc_expr(&s[..i])?;
        let right = parse_calc_expr(&s[i + 1..])?;
        return Some(Length::Calc(Box::new(left), op, Box::new(right)));
    }
    if s.starts_with('(') && s.ends_with(')') {
        return parse_calc_expr(&s[1..s.len() - 1]);
    }
    Length::parse(s)
}

/// A CSS time value (for transitions and animations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Time(pub f32, pub TimeUnit);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimeUnit {
    Ms,
    S,
}

impl Time {
    pub fn parse(s: &str) -> Option<Time> {
        let s = s.trim().to_lowercase();
        // No unitless zero here: CSS <time> requires a unit, and accepting
        // bare "0" made every zero in a mixed value list (text-shadow,
        // box-shadow) parse as a time, serialise back as "0ms" and then
        // fail length re-parsing downstream.
        if !s.ends_with("ms") && !s.ends_with('s') {
            return None;
        }
        if let Some(num) = s.strip_suffix("ms") {
            num.trim()
                .parse::<f32>()
                .ok()
                .map(|v| Time(v, TimeUnit::Ms))
        } else if let Some(num) = s.strip_suffix('s') {
            num.trim()
                .parse::<f32>()
                .ok()
                .map(|v| Time(v * 1000.0, TimeUnit::Ms))
        } else {
            None
        }
    }

    pub fn to_ms(&self) -> f32 {
        match self.1 {
            TimeUnit::Ms => self.0,
            TimeUnit::S => self.0 * 1000.0,
        }
    }
}

/// A CSS angle value (for transforms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Angle(pub f32); // in degrees

impl Angle {
    pub fn parse(s: &str) -> Option<Angle> {
        let s = s.trim().to_lowercase();
        // Check longer suffixes first: "grad" ends with "rad" and would
        // otherwise be mis-split.
        if let Some(num) = s.strip_suffix("deg") {
            num.trim().parse().ok().map(Angle)
        } else if let Some(num) = s.strip_suffix("grad") {
            num.trim()
                .parse::<f32>()
                .ok()
                .map(|v| Angle(v * 0.9))
        } else if let Some(num) = s.strip_suffix("rad") {
            num.trim()
                .parse::<f32>()
                .ok()
                .map(|v| Angle(v.to_degrees()))
        } else if let Some(num) = s.strip_suffix("turn") {
            num.trim().parse::<f32>().ok().map(|v| Angle(v * 360.0))
        } else {
            None
        }
    }
}

/// A CSS easing function for transitions/animations.
#[derive(Debug, Clone, PartialEq)]
pub enum Easing {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
    Steps(usize, StepPosition),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StepPosition {
    Start,
    End,
    Neither,
}

impl Easing {
    pub fn parse(s: &str) -> Option<Easing> {
        let s = s.trim().to_lowercase();
        Some(match s.as_str() {
            "linear" => Easing::Linear,
            "ease" => Easing::Ease,
            "ease-in" => Easing::EaseIn,
            "ease-out" => Easing::EaseOut,
            "ease-in-out" => Easing::EaseInOut,
            _ if s.starts_with("cubic-bezier") => {
                let inner = s
                    .strip_prefix("cubic-bezier(")?
                    .strip_suffix(')')?;
                let parts: Vec<f32> = inner
                    .split(',')
                    .filter_map(|p| p.trim().parse().ok())
                    .collect();
                if parts.len() == 4 {
                    Easing::CubicBezier(parts[0], parts[1], parts[2], parts[3])
                } else {
                    return None;
                }
            }
            _ if s.starts_with("steps") => {
                let inner = s.strip_prefix("steps(")?.strip_suffix(')')?;
                let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
                let count: usize = parts.first()?.parse().ok()?;
                let pos = match parts.get(1) {
                    Some(&"start") => StepPosition::Start,
                    Some(&"end") => StepPosition::End,
                    _ => StepPosition::End,
                };
                Easing::Steps(count, pos)
            }
            _ => return None,
        })
    }

    /// Evaluate the easing function at t (0.0 to 1.0).
    pub fn evaluate(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::Ease => ease_impl(t, 0.25, 0.1, 0.25, 1.0),
            Easing::EaseIn => ease_impl(t, 0.42, 0.0, 1.0, 1.0),
            Easing::EaseOut => ease_impl(t, 0.0, 0.0, 0.58, 1.0),
            Easing::EaseInOut => ease_impl(t, 0.42, 0.0, 0.58, 1.0),
            Easing::CubicBezier(x1, y1, x2, y2) => {
                cubic_bezier_evaluate(t, *x1, *y1, *x2, *y2)
            }
            Easing::Steps(n, pos) => {
                let n = *n as f32;
                match pos {
                    StepPosition::Start => ((t * n).ceil()) / n,
                    StepPosition::End => ((t * n).floor()) / n,
                    StepPosition::Neither => ((t * n).round()) / n,
                }
            }
        }
    }
}

fn ease_impl(t: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    cubic_bezier_evaluate(t, x1, y1, x2, y2)
}

fn cubic_bezier_evaluate(t: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    // Solve for the parameter u where x(u) = t, then return y(u)
    // Using Newton-Raphson
    let mut u = t;
    for _ in 0..8 {
        let x = cubic_bezier_coord(u, x1, x2) - t;
        if x.abs() < 1e-6 {
            break;
        }
        let dx = cubic_bezier_derivative(u, x1, x2);
        if dx.abs() < 1e-6 {
            break;
        }
        u -= x / dx;
        u = u.clamp(0.0, 1.0);
    }
    cubic_bezier_coord(u, y1, y2)
}

fn cubic_bezier_coord(t: f32, p1: f32, p2: f32) -> f32 {
    let mt = 1.0 - t;
    3.0 * mt * mt * t * p1 + 3.0 * mt * t * t * p2 + t * t * t
}

fn cubic_bezier_derivative(t: f32, p1: f32, p2: f32) -> f32 {
    let mt = 1.0 - t;
    3.0 * mt * mt * p1 + 6.0 * mt * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
}

/// A CSS transform function.
#[derive(Debug, Clone, PartialEq)]
pub enum Transform {
    None,
    Translate { x: Length, y: Length },
    TranslateX(Length),
    TranslateY(Length),
    Scale { x: f32, y: f32 },
    ScaleX(f32),
    ScaleY(f32),
    Rotate(Angle),
    Skew { x: Angle, y: Angle },
    SkewX(Angle),
    SkewY(Angle),
    Matrix([f32; 6]),
    // Combined list of transforms
    List(Vec<Transform>),
}

impl Transform {
    /// Serialize back into CSS syntax (used by transitions and computed style).
    pub fn to_css_string(&self) -> String {
        match self {
            Transform::None => "none".to_string(),
            Transform::Translate { x, y } => format!("translate({}, {})", x, y),
            Transform::TranslateX(x) => format!("translateX({})", x),
            Transform::TranslateY(y) => format!("translateY({})", y),
            Transform::Scale { x, y } => format!("scale({}, {})", x, y),
            Transform::ScaleX(x) => format!("scaleX({})", x),
            Transform::ScaleY(y) => format!("scaleY({})", y),
            Transform::Rotate(angle) => format!("rotate({}deg)", angle.0),
            Transform::Skew { x, y } => format!("skew({}deg, {}deg)", x.0, y.0),
            Transform::SkewX(angle) => format!("skewX({}deg)", angle.0),
            Transform::SkewY(angle) => format!("skewY({}deg)", angle.0),
            Transform::Matrix(m) => format!(
                "matrix({}, {}, {}, {}, {}, {})",
                m[0], m[1], m[2], m[3], m[4], m[5]
            ),
            Transform::List(list) => list
                .iter()
                .map(|item| item.to_css_string())
                .filter(|item| item != "none")
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    pub fn parse(s: &str) -> Option<Transform> {
        let s = s.trim();
        if s == "none" {
            return Some(Transform::None);
        }

        // Parse a list of transform functions
        let mut transforms = Vec::new();
        let mut remaining = s;
        while !remaining.is_empty() {
            let remaining_trimmed = remaining.trim_start();
            if remaining_trimmed.is_empty() {
                break;
            }
            let (transform, rest) = parse_single_transform(remaining_trimmed)?;
            transforms.push(transform);
            remaining = rest;
        }

        if transforms.len() == 1 {
            Some(transforms.into_iter().next().unwrap())
        } else {
            Some(Transform::List(transforms))
        }
    }
}

fn parse_single_transform(s: &str) -> Option<(Transform, &str)> {
    let paren_start = s.find('(')?;
    let func_name = s[..paren_start].trim().to_lowercase();
    let paren_end = s[paren_start..].find(')')? + paren_start;
    let args_str = &s[paren_start + 1..paren_end];
    let rest = &s[paren_end + 1..];

    let args: Vec<&str> = args_str
        .split([',', ' '])
        .filter(|a| !a.is_empty())
        .collect();

    let transform = match func_name.as_str() {
        "translate" => {
            let x = Length::parse(args.first()?)?;
            let y = args.get(1).map(|a| Length::parse(a)).unwrap_or(Some(Length::Px(0.0)))?;
            Transform::Translate { x, y }
        }
        "translatex" => Transform::TranslateX(Length::parse(args.first()?)?),
        "translatey" => Transform::TranslateY(Length::parse(args.first()?)?),
        "scale" => {
            let x: f32 = args.first()?.parse().ok()?;
            let y: f32 = args.get(1).map(|a| a.parse().ok()).unwrap_or(Some(x))?;
            Transform::Scale { x, y }
        }
        "scalex" => Transform::ScaleX(args.first()?.parse().ok()?),
        "scaley" => Transform::ScaleY(args.first()?.parse().ok()?),
        "rotate" => Transform::Rotate(Angle::parse(args.first()?)?),
        "skew" => {
            let x = Angle::parse(args.first()?)?;
            let y = args.get(1).map(|a| Angle::parse(a)).unwrap_or(Some(Angle(0.0)))?;
            Transform::Skew { x, y }
        }
        "skewx" => Transform::SkewX(Angle::parse(args.first()?)?),
        "skewy" => Transform::SkewY(Angle::parse(args.first()?)?),
        "matrix"
            if args.len() == 6 => {
                let mut m = [0.0f32; 6];
                for (i, a) in args.iter().enumerate() {
                    m[i] = a.parse().ok()?;
                }
                Transform::Matrix(m)
            }
        _ => return None,
    };

    Some((transform, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_colors() {
        assert_eq!(Color::parse("#fff"), Some(Color::rgb(255, 255, 255)));
        assert_eq!(Color::parse("#abc"), Some(Color::rgb(170, 187, 204)));
        assert_eq!(
            Color::parse("#e94560"),
            Some(Color::rgb(233, 69, 96))
        );
        assert_eq!(Color::parse("#16213e"), Some(Color::rgb(22, 33, 62)));
        // 4-digit and 8-digit alpha forms
        let c = Color::parse("#ff000080").unwrap();
        assert!((c.a - 128.0 / 255.0).abs() < 1e-3);
        let c = Color::parse("#f00c").unwrap();
        assert!((c.a - 204.0 / 255.0).abs() < 1e-3);
        assert_eq!(Color::parse("#xyz"), None);
        assert_eq!(Color::parse("#12345"), None);
    }

    #[test]
    fn parse_rgb_and_hsl() {
        assert_eq!(Color::parse("rgb(1, 2, 3)"), Some(Color::rgb(1, 2, 3)));
        let c = Color::parse("rgba(1, 2, 3, 0.5)").unwrap();
        assert!((c.a - 0.5).abs() < 1e-6);
        let c = Color::parse("hsl(120, 100%, 50%)").unwrap();
        assert_eq!(c, Color::rgb(0, 255, 0));
    }

    #[test]
    fn named_colors() {
        assert_eq!(Color::parse("darksalmon"), Some(Color::rgb(233, 150, 122)));
        assert_eq!(Color::parse("darkgoldenrod"), Some(Color::rgb(184, 134, 11)));
        assert_eq!(Color::parse("darkkhaki"), Some(Color::rgb(189, 183, 107)));
        assert_eq!(Color::parse("rebeccapurple"), Some(Color::rgb(102, 51, 153)));
        assert_eq!(Color::parse("notacolor"), None);
    }

    #[test]
    fn length_parse_and_units() {
        assert_eq!(Length::parse("10px"), Some(Length::Px(10.0)));
        assert_eq!(Length::parse("1.5em"), Some(Length::Em(1.5)));
        assert_eq!(Length::parse("50%"), Some(Length::Percent(50.0)));
        assert_eq!(Length::parse("auto"), Some(Length::Auto));
        assert_eq!(Length::parse("nonsense"), None);
    }

    #[test]
    fn rem_resolves_against_root_font_size() {
        // 1.5rem must use the ROOT font size, not the element font size.
        let rem = Length::Rem(1.5);
        let px = rem.to_px(32.0, 16.0, 800.0, 600.0, 0.0);
        assert!((px - 24.0).abs() < 1e-6);
        // em still uses the element font size.
        let em = Length::Em(1.5);
        let px = em.to_px(32.0, 16.0, 800.0, 600.0, 0.0);
        assert!((px - 48.0).abs() < 1e-6);
    }

    #[test]
    fn time_parse() {
        assert_eq!(Time::parse("500ms").map(|t| t.to_ms()), Some(500.0));
        assert_eq!(Time::parse("1.5s").map(|t| t.to_ms()), Some(1500.0));
        assert_eq!(Time::parse("0s").map(|t| t.to_ms()), Some(0.0));
        assert_eq!(Time::parse("0ms").map(|t| t.to_ms()), Some(0.0));
        // CSS <time> requires a unit. Accepting bare "0" made every zero in
        // mixed value lists (shadows) parse as a time and serialise as
        // "0ms", which then failed length re-parsing downstream.
        assert_eq!(Time::parse("0"), None);
        assert_eq!(Time::parse("banana"), None);
    }

    #[test]
    fn angle_parse() {
        assert_eq!(Angle::parse("90deg").map(|a| a.0), Some(90.0));
        assert_eq!(Angle::parse("1turn").map(|a| a.0), Some(360.0));
        assert!((Angle::parse("100grad").unwrap().0 - 90.0).abs() < 1e-4);
        assert!((Angle::parse("1.5708rad").unwrap().0 - 90.0).abs() < 1e-2);
    }

    #[test]
    fn easing_evaluate_bounds() {
        assert!((Easing::Linear.evaluate(0.0) - 0.0).abs() < 1e-6);
        assert!((Easing::Linear.evaluate(1.0) - 1.0).abs() < 1e-6);
        assert!((Easing::Linear.evaluate(0.5) - 0.5).abs() < 1e-6);
        // CSS `ease` is cubic-bezier(0.25, 0.1, 0.25, 1): at half the time it
        // has covered well over half the distance (~0.8), and it never
        // overshoots.
        let mid = Easing::Ease.evaluate(0.5);
        assert!((0.6..0.99).contains(&mid), "ease(0.5) = {}", mid);
        // Out-of-range input is clamped, never NaN.
        assert!(Easing::EaseInOut.evaluate(-5.0) >= 0.0);
        assert!(Easing::EaseInOut.evaluate(5.0) <= 1.0);
    }

    #[test]
    fn transform_list_parse() {
        let t = Transform::parse("translate(10px, 20px) rotate(45deg)").unwrap();
        match t {
            Transform::List(items) => {
                assert_eq!(items.len(), 2);
                assert!(matches!(items[0], Transform::Translate { .. }));
                assert!(matches!(items[1], Transform::Rotate(_)));
            }
            other => panic!("expected list, got {:?}", other),
        }
        assert_eq!(Transform::parse("none"), Some(Transform::None));
        assert_eq!(Transform::parse("scale(2)"), Some(Transform::Scale { x: 2.0, y: 2.0 }));
    }
}
