//! Resource loading and decoding: images, SVG, CSS backgrounds, and video.
//!
//! All resources are resolved relative to the document's base directory (or
//! `data:` URLs) and cached by URL so repeated paints stay cheap.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use data_url::DataUrl;
use markup5ever_rcdom::Handle;

use crate::html::NodeData;

/// A decoded RGBA8 image (straight alpha), ready to turn into an SDL texture.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedImage {
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        Some(Self { width, height, rgba })
    }

    pub fn solid(width: u32, height: u32, color: crate::css::Color) -> Self {
        let mut rgba = vec![0u8; width as usize * height as usize * 4];
        for chunk in rgba.chunks_exact_mut(4) {
            chunk[0] = color.r;
            chunk[1] = color.g;
            chunk[2] = color.b;
            chunk[3] = (color.a * 255.0) as u8;
        }
        Self { width, height, rgba }
    }
}

/// Cache for decoded visual resources.
pub struct AssetStore {
    pub base_dir: Option<PathBuf>,
    images: HashMap<String, Option<Rc<DecodedImage>>>,
    inline_svgs: HashMap<usize, Option<Rc<DecodedImage>>>,
    #[cfg(all(feature = "media-mpv", has_mpv))]
    videos: HashMap<String, Option<Rc<media::MpvVideo>>>,
}

impl AssetStore {
    pub fn new(base_dir: Option<PathBuf>) -> Self {
        Self {
            base_dir,
            images: HashMap::new(),
            inline_svgs: HashMap::new(),
            #[cfg(all(feature = "media-mpv", has_mpv))]
            videos: HashMap::new(),
        }
    }

    /// Resolve a potentially relative URL against the document's base directory.
    /// `data:` URLs are returned unchanged; `http(s):` URLs are kept but not fetched
    /// (offline document viewer).
    pub fn resolve_url(&self, url: &str) -> Option<String> {
        let url = url.trim().trim_matches(|c| c == '"' || c == '\'');
        if url.is_empty() {
            return None;
        }
        if url.starts_with("data:") || url.starts_with("http://") || url.starts_with("https://") {
            return Some(url.to_string());
        }
        let stripped = url.strip_prefix("file://").unwrap_or(url);
        let path = Path::new(stripped);
        let full = match self.base_dir {
            Some(ref dir) if path.is_relative() => dir.join(path),
            _ => path.to_path_buf(),
        };
        Some(full.to_string_lossy().to_string())
    }

    /// Load and decode an image (raster or SVG) from a URL, `data:` URI, or file path.
    pub fn image(&mut self, url: &str) -> Option<Rc<DecodedImage>> {
        let key = self.resolve_url(url)?;
        if let Some(cached) = self.images.get(&key) {
            return cached.clone();
        }
        let decoded = decode_resource(&key, self.base_dir.as_deref());
        self.images.insert(key, decoded.clone());
        decoded
    }

    /// Render an inline `<svg>` DOM subtree to a bitmap.
    pub fn inline_svg(&mut self, element: &Handle) -> Option<Rc<DecodedImage>> {
        let key = Rc::as_ptr(element) as usize;
        if let Some(cached) = self.inline_svgs.get(&key) {
            return cached.clone();
        }
        let svg = serialize_svg(element);
        let decoded = render_svg(&svg, self.base_dir.as_deref());
        self.inline_svgs.insert(key, decoded.clone());
        decoded
    }

    /// Intrinsic dimensions for a URL without fully decoding when possible.
    pub fn intrinsic_size(&self, url: &str) -> Option<(u32, u32)> {
        let key = self.resolve_url(url)?;
        if let Some(Some(img)) = self.images.get(&key) {
            return Some((img.width, img.height));
        }
        if key.starts_with("data:") || is_svg_url(&key) {
            return None;
        }
        let bytes = std::fs::read(&key).ok()?;
        if let Ok(size) = imagesize::blob_size(&bytes) {
            return Some((size.width as u32, size.height as u32));
        }
        None
    }

    /// Get (or create) a video player for `url` and render its current frame.
    #[cfg(all(feature = "media-mpv", has_mpv))]
    pub fn video_frame(&mut self, url: &str, width: u32, height: u32) -> Option<Rc<DecodedImage>> {
        let key = self.resolve_url(url)?;
        if !self.videos.contains_key(&key) {
            let player = media::MpvVideo::open(&key);
            if let Some(p) = &player {
                p.set_loop(true);
            }
            self.videos.insert(key.clone(), player);
        }
        let player = self.videos.get(&key)?.as_ref()?;
        player.render_frame(width, height)
    }

    #[cfg(not(all(feature = "media-mpv", has_mpv)))]
    pub fn video_frame(&mut self, _url: &str, _width: u32, _height: u32) -> Option<Rc<DecodedImage>> {
        None
    }

    /// Intrinsic video dimensions, if the player has loaded the file.
    #[cfg(all(feature = "media-mpv", has_mpv))]
    pub fn video_intrinsic_size(&mut self, url: &str) -> Option<(u32, u32)> {
        let key = self.resolve_url(url)?;
        if !self.videos.contains_key(&key) {
            let player = media::MpvVideo::open(&key);
            if let Some(p) = &player { p.set_loop(true); }
            self.videos.insert(key.clone(), player);
        }
        self.videos.get(&key)?.as_ref()?.intrinsic_size()
    }

    #[cfg(not(all(feature = "media-mpv", has_mpv)))]
    pub fn video_intrinsic_size(&mut self, _url: &str) -> Option<(u32, u32)> { None }

    /// Notify video players that the user clicked inside their box (play/pause).
    #[cfg(all(feature = "media-mpv", has_mpv))]
    pub fn toggle_video(&mut self, url: &str) {
        if let Some(Some(player)) = self.resolve_url(url).and_then(|k| self.videos.get(&k).cloned()) {
            player.toggle_pause();
        }
    }

    /// No libmpv on this system: clicking a video is a no-op.
    #[cfg(not(all(feature = "media-mpv", has_mpv)))]
    pub fn toggle_video(&mut self, _url: &str) {}
}

fn is_svg_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    lower.contains(".svg") || lower.contains("image/svg+xml")
}

fn decode_resource(url: &str, base_dir: Option<&Path>) -> Option<Rc<DecodedImage>> {
    let (bytes, mime) = if let Some(rest) = url.strip_prefix("data:") {
        let data_url = DataUrl::process(url).ok()?;
        let mime = data_url.mime_type().to_string();
        let (body, _) = data_url.decode_to_vec().ok()?;
        let _ = rest;
        (body, mime)
    } else {
        (std::fs::read(url).ok()?, String::new())
    };

    if mime.contains("svg") || is_svg_url(url) {
        let text = String::from_utf8_lossy(&bytes);
        return render_svg(&text, base_dir);
    }

    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    DecodedImage::from_rgba(img.width(), img.height(), img.into_raw()).map(Rc::new)
}

/// Render an SVG string into an RGBA bitmap using resvg.
pub fn render_svg(svg: &str, base_dir: Option<&Path>) -> Option<Rc<DecodedImage>> {
    let mut opts = usvg::Options::default();
    opts.resources_dir = base_dir.map(|p| p.to_path_buf());
    let tree = usvg::Tree::from_str(svg, &opts).ok()?;
    let size = tree.size();
    let w = (size.width().ceil() as u32).clamp(1, 8192);
    let h = (size.height().ceil() as u32).clamp(1, 8192);
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    // tiny-skia stores premultiplied alpha; convert to straight alpha.
    let mut rgba = pixmap.data().to_vec();
    for chunk in rgba.chunks_exact_mut(4) {
        let a = chunk[3] as f32 / 255.0;
        if a > 0.0 && a < 1.0 {
            for c in &mut chunk[..3] {
                *c = ((*c as f32 / a).round().clamp(0.0, 255.0)) as u8;
            }
        }
    }
    DecodedImage::from_rgba(w, h, rgba).map(Rc::new)
}

/// Serialize an SVG element subtree back to an SVG document string.
fn serialize_svg(element: &Handle) -> String {
    let mut out = String::new();
    serialize_node(element, &mut out);
    out
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn serialize_node(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.as_ref();
            out.push('<');
            out.push_str(tag);
            for attr in attrs.borrow().iter() {
                out.push(' ');
                out.push_str(attr.name.local.as_ref());
                out.push_str("=\"");
                out.push_str(&escape_xml(&attr.value));
                out.push('"');
            }
            out.push('>');
            for child in node.children.borrow().iter() {
                serialize_node(child, out);
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
        NodeData::Text { contents } => {
            out.push_str(&escape_xml(&contents.borrow()));
        }
        _ => {}
    }
}

/// Extract `url(...)` references from a CSS background-image value.
pub fn extract_urls(value: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find("url(") {
        rest = &rest[start + 4..];
        let Some(end) = rest.find(')') else { break };
        let url = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'');
        if !url.is_empty() {
            urls.push(url.to_string());
        }
        rest = &rest[end + 1..];
    }
    urls
}

/// Parse a simple `linear-gradient(...)` or `radial-gradient(...)` into a bitmap.
pub fn render_gradient(css: &str, width: u32, height: u32) -> Option<Rc<DecodedImage>> {
    let s = css.trim().to_lowercase();
    let is_radial = s.starts_with("radial-gradient(");
    if !s.starts_with("linear-gradient(") && !is_radial {
        return None;
    }
    let inner = s.trim_start_matches("radial-gradient(").trim_start_matches("linear-gradient(");
    let inner = inner.strip_suffix(')')?;
    let parts = split_top_level_comma(inner);
    if parts.len() < 2 {
        return None;
    }
    let mut angle_deg = 180.0f32; // CSS default: to bottom
    let first_lower = parts[0].trim();
    let stops_start = if first_lower.starts_with("to ") || first_lower.ends_with("deg") || first_lower.starts_with("at ") {
        if let Some(v) = first_lower.strip_suffix("deg").and_then(|v| v.trim().parse::<f32>().ok()) {
            angle_deg = v;
        } else {
            angle_deg = match first_lower {
                "to top" => 0.0,
                "to right" => 90.0,
                "to bottom" => 180.0,
                "to left" => 270.0,
                "to top right" => 45.0,
                "to bottom right" => 135.0,
                "to bottom left" => 225.0,
                "to top left" => 315.0,
                _ => 180.0,
            };
        }
        1
    } else {
        0
    };

    let mut stops: Vec<(f32, crate::css::Color)> = Vec::new();
    let stop_parts = &parts[stops_start..];
    for (i, part) in stop_parts.iter().enumerate() {
        let tokens = part.split_whitespace();
        let mut color = None;
        let mut pos = None;
        for tok in tokens {
            if let Some(c) = crate::css::Color::parse(tok) {
                color = Some(c);
            } else if let Some(p) = tok.strip_suffix('%').and_then(|p| p.parse::<f32>().ok()) {
                pos = Some(p / 100.0);
            }
        }
        if let Some(c) = color {
            let p = pos.unwrap_or_else(|| {
                if stop_parts.len() == 1 {
                    0.0
                } else {
                    i as f32 / (stop_parts.len() - 1) as f32
                }
            });
            stops.push((p, c));
        }
    }
    if stops.is_empty() {
        return None;
    }
    if stops.len() == 1 {
        return Some(Rc::new(DecodedImage::solid(width, height, stops[0].1)));
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));

    let w = width.max(1);
    let h = height.max(1);
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    let rad = angle_deg.to_radians();
    let (dx, dy) = (rad.sin(), -rad.cos());
    let cx = w as f32 / 2.0;
    let cy = h as f32 / 2.0;

    for y in 0..h {
        for x in 0..w {
            let t = if is_radial {
                let nx = (x as f32 - cx) / cx.max(1.0);
                let ny = (y as f32 - cy) / cy.max(1.0);
                (nx * nx + ny * ny).sqrt().min(1.0)
            } else {
                // Map pixel indices across the full 0..1 range corner to
                // corner (first pixel at 0, last at 1), then project onto the
                // gradient direction. Sampling at pixel CENTERS shrank the
                // effective range to 1/(2n) .. 1 - 1/(2n), so end stops
                // never reached their exact colors.
                let nx = if w > 1 { x as f32 / (w - 1) as f32 } else { 0.5 };
                let ny = if h > 1 { y as f32 / (h - 1) as f32 } else { 0.5 };
                let proj = (nx - 0.5) * dx + (ny - 0.5) * dy + 0.5;
                proj.clamp(0.0, 1.0)
            };
            let c = sample_stops(&stops, t);
            let idx = ((y as usize * w as usize) + x as usize) * 4;
            rgba[idx] = c.r;
            rgba[idx + 1] = c.g;
            rgba[idx + 2] = c.b;
            rgba[idx + 3] = (c.a * 255.0) as u8;
        }
    }
    let _ = (cx, cy);
    DecodedImage::from_rgba(w, h, rgba).map(Rc::new)
}

fn sample_stops(stops: &[(f32, crate::css::Color)], t: f32) -> crate::css::Color {
    use crate::css::Color;
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for i in 1..stops.len() {
        if t <= stops[i].0 {
            let (t0, c0) = stops[i - 1];
            let (t1, c1) = stops[i];
            let f = if (t1 - t0).abs() < 1e-6 {
                0.0
            } else {
                (t - t0) / (t1 - t0)
            };
            return Color::rgba(
                (c0.r as f32 + (c1.r as f32 - c0.r as f32) * f) as u8,
                (c0.g as f32 + (c1.g as f32 - c0.g as f32) * f) as u8,
                (c0.b as f32 + (c1.b as f32 - c0.b as f32) * f) as u8,
                c0.a + (c1.a - c0.a) * f,
            );
        }
    }
    stops.last().unwrap().1
}

fn split_top_level_comma(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < s.len() {
        out.push(s[start..].trim());
    }
    out
}

/// Optional libmpv-backed video playback (software render API).
#[cfg(all(feature = "media-mpv", has_mpv))]
pub mod media {
    use super::DecodedImage;
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[repr(C)]
    struct MpvRenderParam {
        type_: c_int,
        data: *const c_void,
    }

    extern "C" {
        fn mpv_create() -> *mut c_void;
        fn mpv_initialize(mpv: *mut c_void) -> c_int;
        fn mpv_terminate_destroy(mpv: *mut c_void);
        fn mpv_set_property_string(mpv: *mut c_void, name: *const c_char, value: *const c_char) -> c_int;
        fn mpv_get_property(mpv: *mut c_void, name: *const c_char, format: c_int, out: *mut c_void) -> c_int;
        fn mpv_free(data: *mut c_void);
        fn mpv_command(mpv: *mut c_void, args: *const *const c_char) -> c_int;
        fn mpv_render_context_create(res: *mut *mut c_void, mpv: *mut c_void, params: *const MpvRenderParam) -> c_int;
        fn mpv_render_context_render(ctx: *mut c_void, params: *const MpvRenderParam) -> c_int;
        fn mpv_render_context_free(ctx: *mut c_void);
    }

    const MPV_FORMAT_STRING: c_int = 4;
    const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
    const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
    const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
    const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
    const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
    const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

    fn cstr(s: &str) -> CString {
        CString::new(s).unwrap_or_else(|_| CString::new("").unwrap())
    }

    /// A single `<video>` player backed by libmpv's software renderer.
    pub struct MpvVideo {
        mpv: *mut c_void,
        render: *mut c_void,
        paused: Arc<AtomicBool>,
    }

    // mpv handles are used only from the render/main thread.
    unsafe impl Send for MpvVideo {}

    impl MpvVideo {
        pub fn open(url: &str) -> Option<std::rc::Rc<Self>> {
            unsafe {
                let mpv = mpv_create();
                if mpv.is_null() {
                    return None;
                }
                let vo = cstr("libmpv");
                let path = cstr(url);
                if mpv_set_property_string(mpv, cstr("vo").as_ptr(), vo.as_ptr()) < 0
                    || mpv_set_property_string(mpv, cstr("keep-open").as_ptr(), cstr("yes").as_ptr()) < 0
                    || mpv_set_property_string(mpv, cstr("hwdec").as_ptr(), cstr("no").as_ptr()) < 0
                    || mpv_set_property_string(mpv, cstr("osc").as_ptr(), cstr("no").as_ptr()) < 0
                {
                    mpv_terminate_destroy(mpv);
                    return None;
                }
                if mpv_initialize(mpv) < 0 {
                    mpv_terminate_destroy(mpv);
                    return None;
                }
                let cmd_load = cstr("loadfile");
                let mode = cstr("replace");
                let cmd = [
                    cmd_load.as_ptr(),
                    path.as_ptr(),
                    mode.as_ptr(),
                    ptr::null(),
                ];
                if mpv_command(mpv, cmd.as_ptr()) < 0 {
                    mpv_terminate_destroy(mpv);
                    return None;
                }

                let api_type = cstr("sw");
                let params = [
                    MpvRenderParam { type_: MPV_RENDER_PARAM_API_TYPE, data: api_type.as_ptr() as *const c_void },
                    MpvRenderParam { type_: MPV_RENDER_PARAM_INVALID, data: ptr::null() },
                ];
                let mut render: *mut c_void = ptr::null_mut();
                if mpv_render_context_create(&mut render, mpv, params.as_ptr()) < 0 || render.is_null() {
                    mpv_terminate_destroy(mpv);
                    return None;
                }
                let _ = path;
                Some(std::rc::Rc::new(Self {
                    mpv,
                    render,
                    paused: Arc::new(AtomicBool::new(false)),
                }))
            }
        }

        pub fn set_loop(&self, enabled: bool) {
            unsafe {
                mpv_set_property_string(
                    self.mpv,
                    cstr("loop-file").as_ptr(),
                    cstr(if enabled { "inf" } else { "no" }).as_ptr(),
                );
            }
        }

        pub fn toggle_pause(&self) {
            let next = !self.paused.load(Ordering::Relaxed);
            self.paused.store(next, Ordering::Relaxed);
            unsafe {
                mpv_set_property_string(
                    self.mpv,
                    cstr("pause").as_ptr(),
                    cstr(if next { "yes" } else { "no" }).as_ptr(),
                );
            }
        }

        pub fn intrinsic_size(&self) -> Option<(u32, u32)> {
            unsafe {
                let mut w_ptr: *mut c_char = ptr::null_mut();
                let mut h_ptr: *mut c_char = ptr::null_mut();
                let ok_w = mpv_get_property(self.mpv, cstr("video-params/w").as_ptr(), MPV_FORMAT_STRING, &mut w_ptr as *mut _ as *mut c_void);
                let ok_h = mpv_get_property(self.mpv, cstr("video-params/h").as_ptr(), MPV_FORMAT_STRING, &mut h_ptr as *mut _ as *mut c_void);
                if ok_w < 0 || ok_h < 0 || w_ptr.is_null() || h_ptr.is_null() {
                    return None;
                }
                let w = std::ffi::CStr::from_ptr(w_ptr).to_string_lossy().parse::<u32>().ok();
                let h = std::ffi::CStr::from_ptr(h_ptr).to_string_lossy().parse::<u32>().ok();
                mpv_free(w_ptr as *mut c_void);
                mpv_free(h_ptr as *mut c_void);
                Some((w?, h?))
            }
        }

        pub fn render_frame(&self, width: u32, height: u32) -> Option<std::rc::Rc<DecodedImage>> {
            let w = width.max(1);
            let h = height.max(1);
            let mut rgba = vec![0u8; w as usize * h as usize * 4];
            let size = [w as c_int, h as c_int];
            let fmt = cstr("rgb0");
            let block = 1i32;
            let stride = (w as usize) * 4;
            unsafe {
                let params = [
                    MpvRenderParam { type_: MPV_RENDER_PARAM_SW_SIZE, data: size.as_ptr() as *const c_void },
                    MpvRenderParam { type_: MPV_RENDER_PARAM_SW_FORMAT, data: fmt.as_ptr() as *const c_void },
                    MpvRenderParam { type_: MPV_RENDER_PARAM_SW_STRIDE, data: &stride as *const usize as *const c_void },
                    MpvRenderParam { type_: MPV_RENDER_PARAM_SW_POINTER, data: rgba.as_mut_ptr() as *const c_void },
                    MpvRenderParam { type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: &block as *const i32 as *const c_void },
                    MpvRenderParam { type_: MPV_RENDER_PARAM_INVALID, data: ptr::null() },
                ];
                if mpv_render_context_render(self.render, params.as_ptr()) < 0 {
                    return None;
                }
            }
            for chunk in rgba.chunks_exact_mut(4) {
                chunk[3] = 255;
            }
            DecodedImage::from_rgba(w, h, rgba).map(std::rc::Rc::new)
        }
    }

    impl Drop for MpvVideo {
        fn drop(&mut self) {
            unsafe {
                mpv_render_context_free(self.render);
                mpv_terminate_destroy(self.mpv);
            }
        }
    }

    const MPV_RENDER_PARAM_INVALID: c_int = 0;
}
