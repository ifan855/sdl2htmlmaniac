// Font module — system font discovery and glyph rendering via fontdue.
// No online fonts. Uses fonts installed on the system.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use fontdue::{Font, FontSettings};

use crate::css::FontWeight;

/// A loaded font face with its rendered glyph cache.
pub struct FontFace {
    pub font: Font,
    pub family: String,
    pub weight: FontWeight,
    pub style: String,
    /// True when the requested style is italic/oblique but the loaded face is
    /// upright: glyphs are sheared at raster time, the way browsers
    /// synthesise oblique when the family has no italic cut.
    pub synthesize_italic: bool,
    /// Cached glyph bitmaps: (char, px_size) -> (bitmap, metrics)
    glyph_cache: HashMap<(char, u32), (Vec<u8>, fontdue::Metrics)>,
}

impl FontFace {
    pub fn new(font: Font, family: String, weight: FontWeight, style: String) -> Self {
        Self {
            font,
            family,
            weight,
            style,
            synthesize_italic: false,
            glyph_cache: HashMap::new(),
        }
    }

    /// Get or render a glyph at the given pixel size.
    /// Returns (bitmap, metrics) where bitmap is 8-bit grayscale (alpha).
    pub fn get_glyph(&mut self, ch: char, px_size: f32) -> (Vec<u8>, fontdue::Metrics) {
        let key = (ch, px_size as u32);

        if let Some(cached) = self.glyph_cache.get(&key) {
            return cached.clone();
        }

        let (mut metrics, bitmap) = self.font.rasterize(ch, px_size);
        if self.synthesize_italic && metrics.width > 0 {
            let sheared = shear_oblique(&bitmap, &metrics);
            metrics.width = sheared.1;
            let result = (sheared.0, metrics);
            self.glyph_cache.insert(key, result.clone());
            return result;
        }
        let result = (bitmap, metrics);
        self.glyph_cache.insert(key, result.clone());
        result
    }

    /// Metrics for a glyph without rasterizing it.
    pub fn glyph_metrics(&self, ch: char, px_size: f32) -> fontdue::Metrics {
        self.font.metrics(ch, px_size)
    }
}

/// Shear a glyph bitmap to synthesise an oblique cut (~12 degrees, matching
/// the browsers' synthetic oblique). The advance width is unchanged; the
/// bitmap grows on the right because the top of the glyph leans right.
fn shear_oblique(bitmap: &[u8], metrics: &fontdue::Metrics) -> (Vec<u8>, usize) {
    let width = metrics.width;
    let height = metrics.height;
    // The bitmap's top row sits `ymin + height` above the baseline (fontdue's
    // ymin is the bottom edge of the glyph relative to the baseline).
    let ascent = (metrics.ymin as f32 + metrics.height as f32).max(0.0);
    let shear = 0.21f32;
    let extra = ((shear * ascent).ceil() as usize).max(1);
    let new_width = width + extra;
    let mut out = vec![0u8; new_width * height];
    for row in 0..height {
        let above_baseline = ascent - row as f32;
        if above_baseline <= 0.0 {
            // Below the baseline (descenders): no shift.
            let src = row * width;
            let dst = row * new_width;
            out[dst..dst + width].copy_from_slice(&bitmap[src..src + width]);
            continue;
        }
        let shift = (shear * above_baseline).round() as usize;
        let src = row * width;
        let dst = row * new_width + shift.min(extra);
        out[dst..dst + width].copy_from_slice(&bitmap[src..src + width]);
    }
    (out, new_width)
}

/// Font manager — loads and caches system fonts.
///
/// Both successful and failed lookups are cached: a family that cannot be
/// found on disk is remembered, so callers do not re-scan the font
/// directories over and over (previously this happened once per frame).
pub struct FontManager {
    fonts: HashMap<(String, String, String), Option<FontFace>>,
    default_family: String,
    /// `@font-face` sources registered by the document, keyed by lowercase family.
    registered: HashMap<String, Vec<u8>>,
}

impl FontManager {
    pub fn new() -> Self {
        Self {
            fonts: HashMap::new(),
            default_family: default_font_family(),
            registered: HashMap::new(),
        }
    }

    /// Register an `@font-face` source (raw TTF/OTF bytes).
    pub fn register_font(&mut self, family: &str, data: Vec<u8>) {
        let family = family
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_lowercase();
        if family.is_empty() || data.is_empty() {
            return;
        }
        // Drop cached lookups so the new face is picked up immediately.
        self.fonts.retain(|(key_family, _, _), _| key_family.to_lowercase() != family);
        self.registered.insert(family, data);
    }

    /// Get a font face for the given family/weight/style.
    pub fn get(&mut self, family: &str, weight: FontWeight, style: &str) -> Option<&mut FontFace> {
        let resolved = resolve_family(family, &self.default_family);
        let key = (resolved.clone(), weight_key(weight), style.to_string());

        if !self.fonts.contains_key(&key) {
            let wants_italic = style.contains("italic") || style.contains("oblique");
            let make_face = |(font, file_italic): (Font, bool)| {
                let mut face =
                    FontFace::new(font, resolved.clone(), weight, style.to_string());
                face.synthesize_italic = wants_italic && !file_italic;
                face
            };
            let requested = key.0.to_lowercase();
            let web_font = self
                .registered
                .get(&requested)
                .or_else(|| {
                    let trimmed = family
                        .trim()
                        .trim_matches(|c| c == '"' || c == '\'')
                        .to_lowercase();
                    if trimmed != requested {
                        self.registered.get(&trimmed)
                    } else {
                        None
                    }
                })
                .cloned()
                .and_then(|data| Font::from_bytes(data, FontSettings::default()).ok());
            let face = web_font
                .map(|font| make_face((font, false)))
                .or_else(|| load_system_font(&resolved, weight, style).map(make_face))
                // Fall back to the default family, then to any font at all.
                .or_else(|| {
                    if resolved != self.default_family {
                        load_system_font(&self.default_family, weight, style).map(make_face)
                    } else {
                        None
                    }
                })
                .or_else(load_any_font);
            self.fonts.insert(key.clone(), face);
        }

        self.fonts.get_mut(&key)?.as_mut()
    }

    /// Get a font face honouring the full CSS `font-family` list.
    ///
    /// A stylesheet value like `"Liberation Sans", Arial, sans-serif` is a
    /// comma-separated *list* of candidates: the engine must walk it in order
    /// and use the first family that resolves to an installed face (with the
    /// generic families acting as catch-alls). Using the raw list as one
    /// family name made every page with a real font stack fall back to the
    /// default font.
    pub fn get_list(
        &mut self,
        family_value: &str,
        weight: FontWeight,
        style: &str,
    ) -> Option<&mut FontFace> {
        // Fast path: the single-family form is the overwhelmingly common case.
        if !family_value.contains(',') {
            return self.get(family_value, weight, style);
        }
        for family in split_family_list(family_value) {
            if self.get(&family, weight, style).is_some() {
                // `get` caches per family, so re-fetching for the borrow is a
                // hash lookup.
                return self.get(&family, weight, style);
            }
        }
        self.get(family_value, weight, style)
    }

    /// Get the default font.
    pub fn get_default(&mut self) -> Option<&mut FontFace> {
        let family = self.default_family.clone();
        self.get(&family, FontWeight::Normal, "normal")
    }
}

impl Default for FontManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Map a requested family to something loadable. Generic CSS families
/// (serif, monospace, …) are translated to concrete candidates.
fn resolve_family<'a>(family: &'a str, default_family: &'a str) -> String {
    let trimmed = family.trim_matches(|c| c == '"' || c == '\'');
    // Android ships Roboto/Noto under /system/fonts; map the generic CSS
    // families to names that exist there so pages render in the real face
    // instead of "whatever font file the fallback walk finds first".
    #[cfg(target_os = "android")]
    {
        match trimmed.to_lowercase().as_str() {
            "" | "sans-serif" | "default" | "system-ui" | "ui-sans-serif" => {
                return "Roboto".to_string();
            }
            "serif" => return "NotoSerif".to_string(),
            "monospace" => return "DroidSansMono".to_string(),
            _ => {}
        }
    }
    match trimmed.to_lowercase().as_str() {
        "" | "sans-serif" | "default" | "system-ui" | "ui-sans-serif" => default_family.to_string(),
        "serif" => "DejaVu Serif".to_string(),
        "monospace" => "DejaVu Sans Mono".to_string(),
        "cursive" => "Comic Sans MS".to_string(),
        "fantasy" => "DejaVu Sans".to_string(),
        other => other.to_string(),
    }
}

/// True when the CSS family is one of the generic keywords that any
/// fontconfig result may satisfy (fontconfig itself picks the configured
/// default for them).
fn is_generic_family(family: &str) -> bool {
    matches!(
        family.trim_matches(|c| c == '"' || c == '\'').to_lowercase().as_str(),
        "" | "sans-serif" | "serif" | "monospace" | "cursive" | "fantasy" | "system-ui"
            | "ui-sans-serif" | "ui-serif" | "ui-monospace" | "ui-rounded" | "math"
            | "-apple-system" | "default"
    )
}

/// Metric-compatible families fontconfig substitutes automatically; a
/// fc-match hit for these counts even when the matched family name differs
/// (Arial → Liberation Sans is the classic Linux case, and every browser does
/// the same substitution through fontconfig).
fn is_known_alias_family(family: &str) -> bool {
    matches!(
        family.trim_matches(|c| c == '"' || c == '\'').to_lowercase().as_str(),
        "arial" | "helvetica" | "times" | "times new roman" | "courier" | "courier new"
            | "verdana" | "georgia" | "trebuchet ms" | "tahoma" | "arial narrow"
            | "palatino" | "palatino linotype" | "book antiqua" | "garamond" | "ms pgothic"
            | "segoe ui" | "calibri" | "cambria" | "consolas" | "candara" | "corbel"
            | "constantia"
    )
}

/// Split a CSS `font-family` list into individual family names, removing
/// quotes and trimming whitespace: `"Liberation Sans", Arial, sans-serif`
/// becomes three entries.
pub fn split_family_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|part| {
            part.trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Map a CSS numeric weight to fontconfig's weight scale.
fn fc_weight(css_weight: i32) -> i32 {
    match css_weight {
        100 => 0,   // Thin
        200 => 40,  // ExtraLight
        300 => 50,  // Light
        400 => 80,  // Regular
        500 => 100, // Medium
        600 => 180, // DemiBold
        700 => 200, // Bold
        800 => 205, // ExtraBold
        _ => 210,   // Black (900)
    }
}

/// Ask fontconfig for the file backing a family/weight/style combination.
/// Returns the file plus the family name fontconfig actually matched, so
/// callers can tell a real hit from the fallback-to-default behaviour
/// (fc-match always answers with *something*).
#[cfg(all(unix, not(target_os = "macos")))]
fn fc_match_file(family: &str, weight_num: i32, is_italic: bool) -> Option<(PathBuf, String)> {
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};

    type FcKey = (String, i32, bool);
    static CACHE: OnceLock<Mutex<HashMap<FcKey, Option<(PathBuf, String)>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key: FcKey = (
        family.trim_matches(|c| c == '"' || c == '\'').to_lowercase(),
        weight_num,
        is_italic,
    );
    if let Ok(map) = cache.lock() {
        if let Some(hit) = map.get(&key) {
            return hit.clone();
        }
    }

    let pattern = format!(
        "{}:weight={}:slant={}",
        key.0,
        fc_weight(weight_num),
        if is_italic { 100 } else { 0 }
    );
    let output = Command::new("fc-match")
        .arg("--format")
        .arg("%{file}\n%{family}")
        .arg(&pattern)
        .output();
    let result = output.ok().and_then(|out| {
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let file = lines.next()?.trim().to_string();
        let matched_family = lines.next().unwrap_or("").trim().to_string();
        if file.is_empty() {
            return None;
        }
        Some((PathBuf::from(file), matched_family))
    });

    // Reject fontconfig's fallback-to-default when the requested family is a
    // concrete name that is simply not installed: the font-family list must
    // then continue with its next candidate. Generics and the known
    // metric-alias families accept whatever fontconfig picked.
    let accepted = result.as_ref().map_or(false, |(path, matched)| {
        if !path.exists() {
            return false;
        }
        if is_generic_family(&key.0) || is_known_alias_family(&key.0) {
            return true;
        }
        let requested_norm = key.0.replace(' ', "").to_lowercase();
        let matched_norm = matched.replace(' ', "").to_lowercase();
        requested_norm == matched_norm
    });
    let value = if accepted { result } else { None };
    if let Ok(mut map) = cache.lock() {
        map.insert(key, value.clone());
    }
    value
}

#[cfg(all(unix, not(target_os = "macos")))]
fn fc_file_for(family: &str, weight_num: i32, is_italic: bool) -> Option<PathBuf> {
    fc_match_file(family, weight_num, is_italic).map(|(path, _)| path)
}

fn weight_key(weight: FontWeight) -> String {
    match weight {
        FontWeight::Normal => "400",
        FontWeight::Bold => "700",
        FontWeight::Bolder => "700",
        FontWeight::Lighter => "300",
        FontWeight::W100 => "100",
        FontWeight::W200 => "200",
        FontWeight::W300 => "300",
        FontWeight::W400 => "400",
        FontWeight::W500 => "500",
        FontWeight::W600 => "600",
        FontWeight::W700 => "700",
        FontWeight::W800 => "800",
        FontWeight::W900 => "900",
    }
    .to_string()
}

/// Get the default system font family name.
fn default_font_family() -> String {
    #[cfg(target_os = "windows")]
    {
        "Segoe UI".to_string()
    }
    #[cfg(target_os = "macos")]
    {
        "Helvetica Neue".to_string()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "DejaVu Sans".to_string()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        "sans-serif".to_string()
    }
}

/// Find and load a system font file. Returns the font plus whether the file
/// itself is an italic/oblique cut (used for synthetic oblique decisions).
fn load_system_font(family: &str, weight: FontWeight, style: &str) -> Option<(Font, bool)> {
    let path = find_font_file(family, weight, style)?;
    let file_italic = {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        name.contains("italic") || name.contains("oblique")
    };
    let bytes = std::fs::read(&path).ok()?;
    Font::from_bytes(bytes, FontSettings::default())
        .ok()
        .map(|font| (font, file_italic))
}

/// Last-resort fallback: load the first loadable font file on the system.
fn load_any_font() -> Option<FontFace> {
    for dir in font_directories() {
        if let Ok(files) = walk_dir(&dir) {
            for path in files {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !(name.ends_with(".ttf") || name.ends_with(".otf") || name.ends_with(".ttc")) {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                        return Some(FontFace::new(
                            font,
                            path.file_stem()?.to_string_lossy().to_string(),
                            FontWeight::Normal,
                            "normal".to_string(),
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Directories that may contain fonts on this platform.
fn font_directories() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        vec![std::env::var("WINDIR")
            .map(|d| PathBuf::from(d).join("Fonts"))
            .unwrap_or_else(|_| PathBuf::from("C:\\Windows\\Fonts"))]
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
            PathBuf::from(home).join("Library/Fonts"),
        ]
    }
    #[cfg(target_os = "android")]
    {
        // Android ships its fonts outside the usual Linux locations.
        vec![
            PathBuf::from("/system/fonts"),
            PathBuf::from("/product/fonts"),
            PathBuf::from("/system/font"),
        ]
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
            PathBuf::from(&home).join(".fonts"),
            PathBuf::from(&home).join(".local/share/fonts"),
        ]
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        Vec::new()
    }
}

/// Find the file path of a system font.
fn find_font_file(family: &str, weight: FontWeight, style: &str) -> Option<PathBuf> {
    let weight_num = weight_key(weight).parse::<i32>().unwrap_or(400);
    let is_bold = weight_num >= 600;
    let is_italic = style.contains("italic") || style.contains("oblique");

    #[cfg(target_os = "windows")]
    {
        find_windows_font(family, is_bold, is_italic)
    }
    #[cfg(target_os = "macos")]
    {
        find_macos_font(family, is_bold, is_italic)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        find_linux_font(family, is_bold, is_italic)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        let _ = (family, is_bold, is_italic);
        None
    }
}

/// Find a font on Windows.
#[cfg(target_os = "windows")]
fn find_windows_font(family: &str, is_bold: bool, is_italic: bool) -> Option<PathBuf> {
    let font_dir = std::env::var("WINDIR")
        .map(|d| PathBuf::from(d).join("Fonts"))
        .unwrap_or_else(|_| PathBuf::from("C:\\Windows\\Fonts"));

    let style_suffix = match (is_bold, is_italic) {
        (true, true) => " Bold Italic",
        (true, false) => " Bold",
        (false, true) => " Italic",
        (false, false) => "",
    };

    let candidates = [
        format!("{}{}.ttf", family, style_suffix),
        format!("{} -{}.ttf", family, style_suffix),
        format!("{}.ttf", family),
        format!("{}.otf", family),
        format!("{} Regular.ttf", family),
    ];

    for candidate in &candidates {
        let path = font_dir.join(candidate);
        if path.exists() {
            return Some(path);
        }
    }

    for fallback in ["segoeui.ttf", "arial.ttf", "calibri.ttf", "tahoma.ttf"] {
        let path = font_dir.join(fallback);
        if path.exists() {
            return Some(path);
        }
    }

    None
}

/// Find a font on macOS.
#[cfg(target_os = "macos")]
fn find_macos_font(family: &str, is_bold: bool, is_italic: bool) -> Option<PathBuf> {
    let font_dirs = [
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/Library/Fonts"),
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Fonts"),
    ];

    let style_suffix = match (is_bold, is_italic) {
        (true, true) => "BoldItalic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    };

    let family_no_spaces = family.replace(' ', "");

    for dir in &font_dirs {
        let candidates = [
            format!("{}/{}.ttf", dir.display(), family),
            format!("{}/{}-{}.ttf", dir.display(), family, style_suffix),
            format!("{}/{}{}.ttf", dir.display(), family_no_spaces, style_suffix),
            format!("{}/{}.otf", dir.display(), family),
        ];
        for candidate in &candidates {
            let path = PathBuf::from(candidate);
            if path.exists() {
                return Some(path);
            }
        }

        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.contains(family)
                    && (name.ends_with(".ttf") || name.ends_with(".otf") || name.ends_with(".ttc"))
                    && name.contains(style_suffix)
                {
                    return Some(entry.path());
                }
            }
        }
    }

    for dir in &font_dirs {
        for fallback in ["Helvetica.ttc", "Arial.ttf", ".Helvetica.ttc"] {
            let path = dir.join(fallback);
            if path.exists() {
                return Some(path);
            }
        }
    }

    None
}

/// Find a font on Linux.
#[cfg(all(unix, not(target_os = "macos")))]
fn find_linux_font(family: &str, is_bold: bool, is_italic: bool) -> Option<PathBuf> {
    let weight_num = if is_bold { 700 } else { 400 };

    // Primary: fontconfig, the same way every Linux browser resolves fonts.
    // It handles family lists, metric aliases (Arial → Liberation Sans) and
    // per-weight face selection without any filename guessing.
    if let Some(path) = fc_file_for(family, weight_num, is_italic) {
        return Some(path);
    }

    // Fallback (no fc-match on the system): walk the font directories.
    let style_str = match (is_bold, is_italic) {
        (true, true) => "bolditalic",
        (true, false) => "bold",
        (false, true) => "italic",
        (false, false) => "regular",
    };

    let family_lower = family.to_lowercase().replace(' ', "");

    // Score a candidate file so an exact family hit always beats a substring
    // match: the old "first file whose name contains the family" walk picked
    // DejaVuSansMono.ttf (directory order!) for "DejaVu Sans", rendering every
    // page in a monospace font.
    let score = |name_no_ext: &str| -> Option<u32> {
        let lower = name_no_ext.to_lowercase();
        if lower == family_lower {
            return Some(0);
        }
        if lower.starts_with(&family_lower)
            && lower
                [family_lower.len()..]
                .chars()
                .next()
                .map_or(true, |c| c == '-' || c == '_')
        {
            return Some(1);
        }
        if lower.contains(&family_lower) {
            return Some(2);
        }
        None
    };

    let mut best: Option<(u32, PathBuf)> = None;
    for dir in font_directories() {
        if !dir.exists() {
            continue;
        }
        if let Ok(files) = walk_dir(&dir) {
            for path in files {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !name.ends_with(".ttf") && !name.ends_with(".otf") && !name.ends_with(".ttc") {
                    continue;
                }
                let name_no_ext = name
                    .trim_end_matches(".ttf")
                    .trim_end_matches(".otf")
                    .trim_end_matches(".ttc");
                let Some(mut rank) = score(name_no_ext) else {
                    continue;
                };
                // Style correctness outranks everything else within a rank.
                let style_ok = name.contains(style_str)
                    || (style_str == "regular"
                        && !name.contains("bold")
                        && !name.contains("italic")
                        && !name.contains("oblique"));
                if !style_ok {
                    // A face of the right family in the wrong style is still
                    // better than a different family (synthesised bold/italic
                    // is not supported, but coverage beats absence).
                    rank += 10;
                }
                // Prefer proportional faces unless the family asks for mono.
                if !family_lower.contains("mono") && name.contains("mono") {
                    rank += 5;
                }
                if best.as_ref().map_or(true, |(b, _)| rank < *b) {
                    best = Some((rank, path.clone()));
                }
            }
        }
    }
    if let Some((_, path)) = best {
        return Some(path);
    }

    // Last resort: DejaVu Sans (almost always present on Linux).
    let fallbacks = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    ];
    for fallback in fallbacks {
        let path = PathBuf::from(fallback);
        if path.exists() {
            return Some(path);
        }
    }

    None
}

/// Recursively walk a directory and collect all files.
fn walk_dir(dir: &std::path::Path) -> std::io::Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Ok(sub) = walk_dir(&path) {
                    result.extend(sub);
                }
            } else {
                result.push(path);
            }
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Shared text measuring / wrapping API (used by layout and the renderer)
// ---------------------------------------------------------------------------

/// Options that affect how text is measured and wrapped.
pub struct TextOptions<'a> {
    pub family: &'a str,
    pub weight: FontWeight,
    pub style: &'a str,
    pub size: f32,
    pub max_width: f32,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub text_transform: &'a str,
    pub white_space: &'a str,
}

impl<'a> TextOptions<'a> {
    /// Width of a single space at the given font size.
    fn space_width(&self, face: &FontFace) -> f32 {
        face.glyph_metrics(' ', self.size).advance_width + self.word_spacing
    }
}

/// Test access to the global font manager.
#[doc(hidden)]
pub fn test_lock_manager() -> std::sync::MutexGuard<'static, FontManager> {
    match global_manager().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Process-wide font manager, shared by the layout estimator and renderer.
fn global_manager() -> &'static Mutex<FontManager> {
    static MANAGER: OnceLock<Mutex<FontManager>> = OnceLock::new();
    MANAGER.get_or_init(|| Mutex::new(FontManager::new()))
}

/// Measure the width of a single line of text in pixels.
/// Returns 0.0 when no font can be loaded (callers fall back to one line).
pub fn measure_line(line: &str, opts: &TextOptions) -> f32 {
    // Measuring is called constantly — once per word while wrapping, once per
    // line while painting — and every call used to take the font lock and walk
    // the string through `glyph_metrics`. Memoising turns a re-layout of an
    // unchanged page into hash lookups.
    type MeasureKey = (String, String, String, String, String, u32, u32, u32);
    static CACHE: OnceLock<Mutex<HashMap<MeasureKey, f32>>> = OnceLock::new();
    /// Bounded; a busy document with animated text cannot grow this forever.
    const MAX_ENTRIES: usize = 32_768;

    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key: MeasureKey = (
        line.to_string(),
        opts.family.to_string(),
        weight_key(opts.weight),
        opts.style.to_string(),
        opts.text_transform.to_string(),
        opts.size.to_bits(),
        opts.letter_spacing.to_bits(),
        opts.word_spacing.to_bits(),
    );
    if let Ok(map) = cache.lock() {
        if let Some(width) = map.get(&key) {
            return *width;
        }
    }

    let width = {
        let mut manager = match global_manager().lock() {
            Ok(m) => m,
            Err(_) => return 0.0,
        };
        let Some(face) = manager.get_list(opts.family, opts.weight, opts.style) else {
            return 0.0;
        };
        let text = apply_text_transform(line, opts.text_transform);
        let mut width = 0.0f32;
        for ch in text.chars() {
            if ch == ' ' {
                width += opts.space_width(face);
            } else {
                width += face.glyph_metrics(ch, opts.size).advance_width + opts.letter_spacing;
            }
        }
        width
    };

    if let Ok(mut map) = cache.lock() {
        if map.len() >= MAX_ENTRIES {
            map.clear();
        }
        map.insert(key, width);
    }
    width
}

/// Wrap text into lines that fit `opts.max_width`.
///
/// - `white-space: pre`/`pre-wrap` splits on newlines without word wrapping.
/// - `white-space: nowrap` keeps everything on one line.
/// - Otherwise, words are greedily packed onto lines.
///
/// When no font can be loaded, the text is treated as a single line so that
/// callers still get a sensible one-line height estimate.
pub fn wrap_text(text: &str, opts: &TextOptions) -> Vec<String> {
    let text = apply_text_transform(text, opts.text_transform);

    let preserve_newlines = opts.white_space.starts_with("pre");
    let no_wrap = opts.white_space == "nowrap" || opts.white_space == "pre";

    if preserve_newlines || no_wrap {
        let lines: Vec<String> = if preserve_newlines {
            text.split('\n')
                .map(|l| l.trim_end_matches('\r').to_string())
                .collect()
        } else {
            vec![text.split_whitespace().collect::<Vec<_>>().join(" ")]
        };
        return if lines.is_empty() { vec![String::new()] } else { lines };
    }

    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }

    let max_width = opts.max_width.max(0.0);
    if max_width <= 0.0 {
        return vec![words.join(" ")];
    }

    // Fast path: if measuring is unavailable (no font), one line.
    let full = words.join(" ");
    if measure_line(&full, opts) == 0.0 {
        return vec![full];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    for word in words {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{} {}", current, word)
        };
        if !current.is_empty() && measure_line(&candidate, opts) > max_width {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(full);
    }
    lines
}

/// Apply `text-transform` to a string.
pub fn apply_text_transform(text: &str, transform: &str) -> String {
    match transform {
        "uppercase" => text.to_uppercase(),
        "lowercase" => text.to_lowercase(),
        "capitalize" => {
            let mut out = String::with_capacity(text.len());
            let mut capitalize_next = true;
            for ch in text.chars() {
                if ch.is_whitespace() {
                    capitalize_next = true;
                    out.push(ch);
                } else if capitalize_next {
                    out.extend(ch.to_uppercase());
                    capitalize_next = false;
                } else {
                    out.push(ch);
                }
            }
            out
        }
        _ => text.to_string(),
    }
}

/// Natural line height (`line-height: normal`) for a face, in pixels: the font's
/// own ascent + descent + line gap.
///
/// Layout asks for this per line, so results are memoised per face/size; the
/// lookup itself would otherwise walk the system font directories the first
/// time and take the global font lock every call.
pub fn normal_line_height(
    family: &str,
    weight: FontWeight,
    style: &str,
    px_size: f32,
) -> f32 {
    type MetricsKey = (String, String, String, u32);
    static CACHE: OnceLock<Mutex<HashMap<MetricsKey, f32>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (
        family.to_string(),
        weight_key(weight),
        style.to_string(),
        px_size.to_bits(),
    );
    if let Ok(map) = cache.lock() {
        if let Some(value) = map.get(&key) {
            return *value;
        }
    }
    let value = match global_manager().lock() {
        Ok(mut manager) => match manager.get_list(family, weight, style) {
            Some(face) => face
                .font
                .horizontal_line_metrics(px_size)
                .map(|m| (m.ascent - m.descent + m.line_gap).max(px_size))
                .unwrap_or(px_size * 1.2),
            None => px_size * 1.2,
        },
        Err(_) => px_size * 1.2,
    };
    if let Ok(mut map) = cache.lock() {
        map.insert(key, value);
    }
    value
}

/// (ascent, descent) of a face at `px_size`, in pixels (descent is positive).
///
/// Used by the inline layout to build real line boxes: the baseline comes
/// from font metrics instead of the previous heuristic offsets, so mixed
/// font sizes on one line align the way a browser aligns them.
pub fn ascent_descent(family: &str, weight: FontWeight, style: &str, px_size: f32) -> (f32, f32) {
    type MetricsKey = (String, String, String, u32);
    static CACHE: OnceLock<Mutex<HashMap<MetricsKey, (f32, f32)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (
        family.to_string(),
        weight_key(weight),
        style.to_string(),
        px_size.to_bits(),
    );
    if let Ok(map) = cache.lock() {
        if let Some(value) = map.get(&key) {
            return *value;
        }
    }
    let value = match global_manager().lock() {
        Ok(mut manager) => match manager.get_list(family, weight, style) {
            Some(face) => face
                .font
                .horizontal_line_metrics(px_size)
                .map(|m| (m.ascent, -m.descent))
                .unwrap_or((px_size * 0.9, px_size * 0.3)),
            None => (px_size * 0.9, px_size * 0.3),
        },
        Err(_) => (px_size * 0.9, px_size * 0.3),
    };
    if let Ok(mut map) = cache.lock() {
        map.insert(key, value);
    }
    value
}

/// Identity of one rasterised text line: family, face, size, spacing and
/// colour. Two draws that produce the same key share a single GPU texture, so
/// repainting static text costs a blit instead of a full rasterise + upload.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TextKey {
    text: String,
    family: String,
    weight: String,
    style: String,
    /// Font size, letter spacing and word spacing as raw `f32` bit patterns so
    /// the key stays `Eq + Hash`.
    size_bits: u32,
    letter_spacing_bits: u32,
    word_spacing_bits: u32,
    color: [u8; 4],
    /// Text-shadow blur radius (px, bits) baked into the raster.
    blur_bits: u32,
}

impl TextKey {
    pub fn new(
        text: &str,
        style: &crate::css::ComputedStyle,
        px_size: f32,
        color: crate::css::Color,
        letter_spacing: f32,
        word_spacing: f32,
    ) -> Self {
        Self::with_blur(
            text, style, px_size, color, letter_spacing, word_spacing, 0.0,
        )
    }

    /// Key for a rasterised line whose shadow blur is baked in.
    #[allow(clippy::too_many_arguments)]
    pub fn with_blur(
        text: &str,
        style: &crate::css::ComputedStyle,
        px_size: f32,
        color: crate::css::Color,
        letter_spacing: f32,
        word_spacing: f32,
        blur: f32,
    ) -> Self {
        Self {
            text: text.to_string(),
            family: style.font_family.clone(),
            weight: weight_key(style.font_weight),
            style: style.font_style.clone(),
            size_bits: px_size.to_bits(),
            letter_spacing_bits: letter_spacing.to_bits(),
            word_spacing_bits: word_spacing.to_bits(),
            color: [
                color.r,
                color.g,
                color.b,
                (color.a.clamp(0.0, 1.0) * 255.0).round() as u8,
            ],
            blur_bits: blur.max(0.0).to_bits(),
        }
    }
}

/// Rasterised text lines kept as GPU textures, keyed by [`TextKey`].
///
/// Text used to be re-rasterised into a fresh `Surface` and uploaded as a new
/// `Texture` on every single frame, which dominated the cost of an animation
/// (hover transitions repaint the whole page ~60 times a second). Caching the
/// textures makes a repeated line one blit.
pub struct TextCache {
    entries: HashMap<TextKey, sdl2::render::Texture<'static>>,
}

impl Default for TextCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TextCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// The cached texture for `key`, if it is still resident.
    pub fn get(
        &mut self,
        key: &TextKey,
    ) -> Option<&mut sdl2::render::Texture<'static>> {
        self.entries.get_mut(key)
    }

    /// Forget everything (used when fonts are re-registered).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Upload `surface` as a texture and remember it under `key`.
    ///
    /// `textures` must be the creator of the renderer that owns this cache —
    /// see the safety note below.
    pub fn insert(
        &mut self,
        textures: &sdl2::render::TextureCreator<sdl2::video::WindowContext>,
        key: TextKey,
        surface: &sdl2::surface::Surface<'_>,
    ) {
        // Bounded so text that keeps changing (unusual, but possible through
        // CSS counters/timers) cannot grow the cache without limit.
        const MAX_ENTRIES: usize = 4096;
        let Ok(texture) = textures.create_texture_from_surface(surface) else {
            return;
        };
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.clear();
        }
        // SAFETY: the texture is owned by this cache, which lives in the same
        // `Renderer` as the `TextureCreator` that produced it and is dropped
        // before the canvas those borrows reach — so the texture never outlives
        // its renderer, and it is only ever drawn through that renderer.
        let texture: sdl2::render::Texture<'static> = unsafe { std::mem::transmute(texture) };
        self.entries.insert(key, texture);
    }
}

/// Render a line of text to an SDL2 ARGB surface using fontdue glyph bitmaps.
/// (Called by the renderer; kept here next to the font code.)
pub fn render_text_surface<'a>(
    font: &mut FontFace,
    text: &str,
    px_size: f32,
    color: crate::css::Color,
    letter_spacing: f32,
    word_spacing: f32,
) -> Option<sdl2::surface::Surface<'a>> {
    use sdl2::pixels::Color as SdlColor;
    use sdl2::pixels::PixelFormatEnum;
    use sdl2::surface::Surface;

    let text_width = measure_with_face(font, text, px_size, letter_spacing, word_spacing);
    let width = (text_width.ceil() as u32).max(1);
    // Size the strip from the face's own metrics (falling back to a 1.2em
    // approximation) so ascenders and descenders are never clipped and the
    // baseline sits where the layout expects it.
    let (ascent, descent) = font
        .font
        .horizontal_line_metrics(px_size)
        .map(|m| (m.ascent, m.descent))
        .unwrap_or((px_size * 0.88, -px_size * 0.32));
    let ink_height = (ascent - descent).max(px_size * 1.2);
    let height = (ink_height.ceil() as u32).max(1);

    let mut surface = Surface::new(width, height, PixelFormatEnum::ARGB8888).ok()?;

    // Fill with transparent black
    let _ = surface.fill_rect(None, SdlColor::RGBA(0, 0, 0, 0));

    let r = color.r;
    let g = color.g;
    let b = color.b;
    let base_a = (color.a * 255.0) as u8;

    let mut pen_x = 0.0f32;
    let baseline = ascent;
    let pitch = surface.pitch() as usize;

    // Lock the surface for direct pixel access
    surface.with_lock_mut(|buffer| {
        for ch in text.chars() {
            if ch == ' ' {
                let space = font.glyph_metrics(' ', px_size).advance_width + word_spacing;
                pen_x += space;
                continue;
            }

            let (bitmap, metrics) = font.get_glyph(ch, px_size);

            let glyph_x = (pen_x + metrics.xmin as f32) as i32;
            // fontdue semantics (verified empirically): the glyph bottom sits
            // at `baseline - ymin`, i.e. the top at `baseline - ymin - height`.
            let glyph_y = (baseline - metrics.height as f32 - metrics.ymin as f32) as i32;

            for (gy, row) in bitmap.chunks(metrics.width.max(1)).enumerate() {
                for (gx, &alpha) in row.iter().enumerate() {
                    if alpha == 0 {
                        continue;
                    }
                    let px_x = glyph_x + gx as i32;
                    let px_y = glyph_y + gy as i32;
                    if px_x >= 0 && px_x < width as i32 && px_y >= 0 && px_y < height as i32 {
                        let offset = (px_y as usize) * pitch + (px_x as usize) * 4;
                        if offset + 3 < buffer.len() {
                            let a = ((alpha as u16 * base_a as u16) / 255) as u8;
                            // ARGB8888 little-endian: B, G, R, A
                            buffer[offset] = b;
                            buffer[offset + 1] = g;
                            buffer[offset + 2] = r;
                            buffer[offset + 3] = a;
                        }
                    }
                }
            }

            pen_x += metrics.advance_width + letter_spacing;
        }
    });

    Some(surface)
}

/// Measure a line with an already-loaded face (used by the surface renderer).
fn measure_with_face(
    font: &FontFace,
    text: &str,
    px_size: f32,
    letter_spacing: f32,
    word_spacing: f32,
) -> f32 {
    let mut width = 0.0f32;
    for ch in text.chars() {
        if ch == ' ' {
            width += font.glyph_metrics(' ', px_size).advance_width + word_spacing;
        } else {
            width += font.glyph_metrics(ch, px_size).advance_width + letter_spacing;
        }
    }
    width
}
