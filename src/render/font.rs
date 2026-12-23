// Font module — system font discovery and glyph rendering via fontdue.
// No online fonts. Uses fonts installed on the system.

use std::collections::HashMap;
use std::path::PathBuf;

use fontdue::{Font, FontSettings, Metrics};

use crate::css::FontWeight;

/// A loaded font face with its rendered glyph cache.
pub struct FontFace {
    pub font: Font,
    pub family: String,
    pub weight: FontWeight,
    pub style: String,
    /// Cached glyph bitmaps: (char, px_size) -> (bitmap, metrics)
    glyph_cache: HashMap<(char, u32), (Vec<u8>, Metrics)>,
}

impl FontFace {
    pub fn new(font: Font, family: String, weight: FontWeight, style: String) -> Self {
        Self {
            font,
            family,
            weight,
            style,
            glyph_cache: HashMap::new(),
        }
    }

    /// Get or render a glyph at the given pixel size.
    /// Returns (bitmap, metrics) where bitmap is 8-bit grayscale (alpha).
    pub fn get_glyph(&mut self, ch: char, px_size: f32) -> (Vec<u8>, Metrics) {
        let key = (ch, px_size as u32);

        if let Some(cached) = self.glyph_cache.get(&key) {
            return cached.clone();
        }

        let (metrics, bitmap) = self.font.rasterize(ch, px_size);
        let result = (bitmap.clone(), metrics);
        self.glyph_cache.insert(key, result.clone());
        result
    }

    /// Measure the width of a string at the given pixel size.
    pub fn measure(&self, text: &str, px_size: f32) -> f32 {
        let mut width = 0.0;
        for ch in text.chars() {
            let (metrics, _) = self.font.rasterize(ch, px_size);
            width += metrics.advance_width;
        }
        width
    }
}

/// Font manager — loads and caches system fonts.
pub struct FontManager {
    fonts: HashMap<(String, String, String), FontFace>,
    default_family: String,
}

impl FontManager {
    pub fn new() -> Self {
        Self {
            fonts: HashMap::new(),
            default_family: default_font_family(),
        }
    }

    /// Get a font face for the given family/weight/style.
    pub fn get(&mut self, family: &str, weight: FontWeight, style: &str) -> Option<&mut FontFace> {
        let family = if family.is_empty() || family == "sans-serif" {
            self.default_family.clone()
        } else {
            family.trim_matches(|c| c == '"' || c == '\'').to_string()
        };
        let key = (family.clone(), weight_key(weight), style.to_string());

        if !self.fonts.contains_key(&key) {
            let font = load_system_font(&family, weight, style)?;
            let face = FontFace::new(font, family.clone(), weight, style.to_string());
            self.fonts.insert(key.clone(), face);
        }

        self.fonts.get_mut(&key)
    }

    /// Get the default font.
    pub fn get_default(&mut self) -> Option<&mut FontFace> {
        let family = self.default_family.clone();
        self.get(&family, FontWeight::Normal, "normal")
    }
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

/// Find and load a system font file.
fn load_system_font(family: &str, weight: FontWeight, style: &str) -> Option<Font> {
    let path = find_font_file(family, weight, style)?;
    let bytes = std::fs::read(&path).ok()?;
    Font::from_bytes(bytes, FontSettings::default()).ok()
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
    let home = std::env::var("HOME").unwrap_or_default();
    let font_dirs = [
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
        PathBuf::from(&home).join(".fonts"),
        PathBuf::from(&home).join(".local/share/fonts"),
    ];

    let style_str = match (is_bold, is_italic) {
        (true, true) => "bolditalic",
        (true, false) => "bold",
        (false, true) => "italic",
        (false, false) => "regular",
    };

    let family_lower = family.to_lowercase().replace(' ', "");

    for dir in &font_dirs {
        if !dir.exists() {
            continue;
        }
        if let Ok(files) = walk_dir(dir) {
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
                if name.contains(&family_lower) || family_lower.contains(name_no_ext) {
                    let matches_style = name.contains(style_str)
                        || (style_str == "regular"
                            && !name.contains("bold")
                            && !name.contains("italic"));
                    if matches_style {
                        return Some(path);
                    }
                }
            }
        }
    }

    // Fallback: DejaVu Sans (almost always present on Linux)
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
#[cfg(all(unix, not(target_os = "macos")))]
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
