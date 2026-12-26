//! Replaced elements (`<img>`, inline `<svg>`, `<video>`, `<canvas>`,
//! `<input type=image>`, `<iframe>`) and CSS background image resolution.

use std::rc::Rc;

use markup5ever_rcdom::Handle;

use crate::assets::{extract_urls, DecodedImage};
use crate::css::{Color, ComputedStyle, Length};
use crate::html;
use crate::layout::{resolve, LayoutContext};

/// Intrinsic dimensions and/or decoded image for a replaced element.
pub(crate) struct ReplacedContent {
    pub intrinsic: Option<(f32, f32)>,
    pub image: Option<Rc<DecodedImage>>,
    /// Text drawn inside the box (input values, `<select>` labels, alt text).
    pub text: Option<String>,
    /// The text is a placeholder rather than real content.
    pub placeholder: bool,
}

/// Determine whether `element` is a replaced element and gather its content.
pub(crate) fn replaced_content(
    element: &Handle,
    _style: &ComputedStyle,
    ctx: &LayoutContext,
) -> Option<ReplacedContent> {
    let tag = html::tag_name(element)?;
    let mut assets = ctx.assets.borrow_mut();

    match tag.as_str() {
        "img" | "input" => {
            if tag == "input" {
                let input_type = html::get_attribute(element, "type")
                    .unwrap_or_else(|| "text".to_string())
                    .to_lowercase();
                if input_type != "image" {
                    // Text-ish inputs render their value, else their placeholder.
                    let explicit_value = html::get_attribute(element, "value");
                    let is_placeholder = explicit_value.is_none();
                    let value = explicit_value
                        .or_else(|| html::get_attribute(element, "placeholder"))
                        .unwrap_or_default();
                    let (w, h) = match input_type.as_str() {
                        "checkbox" | "radio" => (13.0, 13.0),
                        "range" => (129.0, 16.0),
                        "submit" | "button" | "reset" => {
                            let chars = if value.is_empty() { 6 } else { value.chars().count() };
                            ((chars as f32 * 8.0).max(48.0), 22.0)
                        }
                        "color" => (40.0, 22.0),
                        _ => (169.0, 22.0),
                    };
                    let intrinsic = attr_size(element).unwrap_or((w, h));
                    return Some(ReplacedContent {
                        intrinsic: Some(intrinsic),
                        image: None,
                        text: if value.is_empty() { None } else { Some(value) },
                        placeholder: is_placeholder,
                    });
                }
            }
            let src = html::get_attribute(element, "src");
            // `srcset` fallback: choose a candidate suited to the viewport.
            let srcset_src = if src.is_none() {
                srcset_url(element, ctx)
            } else {
                None
            };
            let chosen = src.clone().or_else(|| srcset_src.clone());
            let mut image = chosen.as_ref().and_then(|url| assets.image(url));
            if image.is_none() {
                if let Some(url) = srcset_src.as_ref() {
                    image = assets.image(url);
                }
            }
            let mut intrinsic = attr_size(element);
            if intrinsic.is_none() {
                if let Some(url) = chosen.as_ref() {
                    if let Some((w, h)) = assets.intrinsic_size(url) {
                        intrinsic = Some((w as f32, h as f32));
                    }
                }
            }
            if intrinsic.is_none() {
                if let Some(img) = image.as_ref() {
                    intrinsic = Some((img.width as f32, img.height as f32));
                }
            }
            // Missing or undecodable image: render a visible placeholder box
            // (like a browser's broken-image frame) and keep the alt text.
            let image = match image {
                Some(img) => Some(img),
                None => Some(Rc::new(DecodedImage::solid(2, 2, Color::rgb(238, 238, 238)))),
            };
            let text = if chosen.is_none() {
                html::get_attribute(element, "alt")
            } else {
                None
            };
            Some(ReplacedContent {
                intrinsic,
                image,
                text,
                placeholder: false,
            })
        }
        "svg" => {
            let image = assets.inline_svg(element);
            let intrinsic = image
                .as_ref()
                .map(|img| (img.width as f32, img.height as f32))
                .or_else(|| viewbox_size(element))
                .or_else(|| attr_size(element));
            Some(ReplacedContent {
                intrinsic,
                image,
                text: None,
                placeholder: false,
            })
        }
        "video" => {
            let src = html::get_attribute(element, "src").or_else(|| {
                html::children(element)
                    .into_iter()
                    .find(|c| html::tag_name(c).as_deref() == Some("source"))
                    .and_then(|c| html::get_attribute(&c, "src"))
            });
            // Opening the player at layout time (not first paint) mirrors how
            // browsers begin loading video data as soon as the element is in
            // the document — a poster or first frame is then already decoded
            // when painting starts.
            let player_size = src
                .as_deref()
                .and_then(|s| assets.video_intrinsic_size(s))
                .map(|(w, h)| (w as f32, h as f32));
            let intrinsic = attr_size(element)
                .or_else(|| src.as_deref().and_then(|s| assets.intrinsic_size(s)).map(|(w, h)| (w as f32, h as f32)))
                .or(player_size)
                .unwrap_or((300.0, 150.0));
            // Poster image is used until a video frame is produced.
            let image = html::get_attribute(element, "poster")
                .and_then(|p| assets.image(&p))
                .or_else(|| {
                    if src.is_none() {
                        Some(Rc::new(DecodedImage::solid(
                            300,
                            150,
                            Color::rgb(30, 30, 30),
                        )))
                    } else {
                        None
                    }
                });
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image,
                text: None,
                placeholder: false,
            })
        }
        "audio" => {
            // Non-JS audio: a compact control strip showing the clip name.
            let label = html::get_attribute(element, "src")
                .or_else(|| {
                    html::children(element)
                        .into_iter()
                        .find(|c| html::tag_name(c).as_deref() == Some("source"))
                        .and_then(|c| html::get_attribute(&c, "src"))
                })
                .map(|src| {
                    let name = src.rsplit('/').next().unwrap_or(src.as_str()).to_string();
                    format!("\u{266A} {}", name)
                })
                .unwrap_or_else(|| "\u{266A} audio".to_string());
            let (w, h) = attr_size(element).unwrap_or((300.0, 32.0));
            let image = DecodedImage::solid(
                w.max(1.0) as u32,
                h.max(1.0) as u32,
                Color::rgb(238, 238, 238),
            );
            Some(ReplacedContent {
                intrinsic: Some((w, h)),
                image: Some(Rc::new(image)),
                text: Some(label),
                placeholder: false,
            })
        }
        "iframe" | "embed" | "object" => {
            // No nesting navigation: show the requested URL in a framed box.
            let label = html::get_attribute(element, "src")
                .or_else(|| html::get_attribute(element, "data"))
                .unwrap_or_else(|| tag.clone());
            let intrinsic = attr_size(element).unwrap_or((300.0, 150.0));
            let image = DecodedImage::solid(
                intrinsic.0.max(1.0) as u32,
                intrinsic.1.max(1.0) as u32,
                Color::rgb(248, 248, 248),
            );
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image: Some(Rc::new(image)),
                text: Some(label),
                placeholder: false,
            })
        }
        "canvas" => {
            let intrinsic = attr_size(element).unwrap_or((300.0, 150.0));
            let (w, h) = (intrinsic.0.max(1.0) as u32, intrinsic.1.max(1.0) as u32);
            let image = Some(Rc::new(DecodedImage::solid(
                w,
                h,
                Color::rgb(255, 255, 255),
            )));
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image,
                text: None,
                placeholder: false,
            })
        }
        "textarea" => {
            // Textarea: the placeholder attribute wins, else its content
            // text. Intrinsic size comes from cols/rows (CSS still applies
            // on top via replaced_dimensions).
            let placeholder = html::get_attribute(element, "placeholder");
            let is_placeholder = placeholder.is_some();
            let text = placeholder.or_else(|| {
                let t = html::text_content(element);
                let t = t.trim().to_string();
                if t.is_empty() {
                    None
                } else {
                    Some(t)
                }
            });
            let font_px = style.font_size.to_px(
                ctx.root_font_size,
                ctx.root_font_size,
                ctx.viewport_width,
                ctx.viewport_height,
                0.0,
            );
            let cols: f32 = html::get_attribute(element, "cols")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(20.0);
            let rows: f32 = html::get_attribute(element, "rows")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(2.0);
            let intrinsic = attr_size(element).unwrap_or((
                (cols * font_px * 0.55).max(40.0),
                (rows * font_px * 1.2).max(20.0),
            ));
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image: None,
                text,
                placeholder: is_placeholder,
            })
        }
        "progress" | "meter" => {
            // The renderer paints the value bar inside the content box; the
            // element just needs a control-sized footprint (author CSS
            // width/height still win in replaced_dimensions).
            let intrinsic = attr_size(element).unwrap_or((160.0, 16.0));
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image: None,
                text: None,
                placeholder: false,
            })
        }
        // <select> shows its selected (or first) option as text.
        "select" => {
            let label = html::children(element)
                .into_iter()
                .filter(|c| html::tag_name(c).as_deref() == Some("option"))
                .find(|c| html::get_attribute(c, "selected").is_some())
                .or_else(|| {
                    html::children(element)
                        .into_iter()
                        .find(|c| html::tag_name(c).as_deref() == Some("option"))
                })
                .map(|c| html::text_content(&c).trim().to_string())
                .unwrap_or_default();
            let intrinsic = attr_size(element).unwrap_or_else(|| {
                let width = (label.chars().count() as f32 * 8.0).max(60.0) + 28.0;
                (width, 22.0)
            });
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image: None,
                text: if label.is_empty() { None } else { Some(label) },
                placeholder: false,
            })
        }
        _ => {
            let _ = assets;
            None
        }
    }
}

/// Pick the best `srcset` candidate for the current viewport width.
fn srcset_url(element: &Handle, ctx: &LayoutContext) -> Option<String> {
    let srcset = html::get_attribute(element, "srcset")?;
    let viewport = ctx.viewport_width.max(1.0);
    let mut best: Option<(f32, String)> = None;
    for candidate in srcset.split(',') {
        let candidate = candidate.trim();
        if candidate.is_empty() {
            continue;
        }
        let mut parts = candidate.split_whitespace();
        let url = match parts.next() {
            Some(url) => url.to_string(),
            None => continue,
        };
        let descriptor = parts.next().unwrap_or("");
        let weight = if let Some(w) = descriptor.strip_suffix('w') {
            w.parse::<f32>().unwrap_or(0.0)
        } else if let Some(x) = descriptor.strip_suffix('x') {
            x.parse::<f32>().unwrap_or(1.0) * viewport
        } else {
            viewport
        };
        // Prefer the smallest candidate that still covers the viewport.
        let better = match &best {
            None => true,
            Some((best_weight, _)) => {
                if weight >= viewport {
                    *best_weight < viewport || weight < *best_weight
                } else {
                    *best_weight < viewport && weight > *best_weight
                }
            }
        };
        if better {
            best = Some((weight, url));
        }
    }
    best.map(|(_, url)| url)
}

/// HTML presentational `width`/`height` attributes.
pub(crate) fn attr_size(element: &Handle) -> Option<(f32, f32)> {
    let w = html::get_attribute(element, "width")
        .and_then(|v| parse_attr_length(&v))
        .or_else(|| {
            html::get_attribute(element, "style")
                .and_then(|_| None)
        });
    let h = html::get_attribute(element, "height").and_then(|v| parse_attr_length(&v));
    match (w, h) {
        (Some(w), Some(h)) => Some((w, h)),
        (Some(w), None) => Some((w, w)),
        (None, Some(h)) => Some((h, h)),
        (None, None) => None,
    }
}

fn parse_attr_length(s: &str) -> Option<f32> {
    let s = s.trim();
    if let Ok(n) = s.parse::<f32>() {
        return Some(n);
    }
    Length::parse(s).map(|l| match l {
        Length::Px(v) | Length::Em(v) | Length::Rem(v) | Length::Percent(v) => v,
        _ => 0.0,
    })
}

fn viewbox_size(element: &Handle) -> Option<(f32, f32)> {
    let vb = html::get_attribute(element, "viewBox")?;
    let nums: Vec<f32> = vb
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f32>().ok())
        .collect();
    if nums.len() >= 4 && nums[2] > 0.0 && nums[3] > 0.0 {
        Some((nums[2], nums[3]))
    } else {
        None
    }
}

/// Compute the border-box width/height of a replaced element given CSS styles
/// and its intrinsic dimensions.
pub(crate) fn replaced_dimensions(
    style: &ComputedStyle,
    font_px: f32,
    ctx: &LayoutContext,
    available_width: f32,
    intrinsic: Option<(f32, f32)>,
    pad_border: (f32, f32, f32, f32), // (pad_lr, pad_tb, bor_lr, bor_tb)
) -> (f32, f32) {
    let (pad_lr, pad_tb, bor_lr, bor_tb) = pad_border;
    let extra_w = match style.box_sizing {
        crate::css::BoxSizing::ContentBox => pad_lr + bor_lr,
        crate::css::BoxSizing::BorderBox => 0.0,
    };
    let extra_h = match style.box_sizing {
        crate::css::BoxSizing::ContentBox => pad_tb + bor_tb,
        crate::css::BoxSizing::BorderBox => 0.0,
    };

    let css_w = match &style.width {
        Length::Auto | Length::None => None,
        l => Some(resolve(l.clone(), font_px, ctx, available_width)),
    };
    let css_h = match &style.height {
        Length::Auto | Length::None => None,
        l => Some(resolve(l.clone(), font_px, ctx, available_width)),
    };

    let mut width = match (css_w, intrinsic) {
        (Some(w), _) => w + extra_w,
        (None, Some((iw, _))) => iw.min(if available_width > 0.0 { available_width } else { iw }) + extra_w,
        (None, None) => 0.0,
    };
    let mut height = match (css_h, intrinsic) {
        (Some(h), _) => h + extra_h,
        (None, Some((iw, ih))) => {
            if iw > 0.0 {
                let content_w = (width - extra_w).max(0.0);
                ih * (content_w / iw) + extra_h
            } else {
                ih + extra_h
            }
        }
        (None, None) => 0.0,
    };

    // aspect-ratio support when only one dimension is specified.
    if let Some(ratio) = style.aspect_ratio {
        if ratio > 0.0 {
            if css_w.is_some() && css_h.is_none() {
                height = (width - extra_w) / ratio + extra_h;
            } else if css_h.is_some() && css_w.is_none() {
                width = (height - extra_h) * ratio + extra_w;
            }
        }
    }

    if !matches!(style.max_width, Length::None) {
        width = width.min(resolve(style.max_width.clone(), font_px, ctx, available_width));
    }
    if !matches!(style.min_width, Length::Auto | Length::None) {
        width = width.max(resolve(style.min_width.clone(), font_px, ctx, available_width));
    }
    if !matches!(style.max_height, Length::None) {
        height = height.min(resolve(style.max_height.clone(), font_px, ctx, available_width));
    }
    if !matches!(style.min_height, Length::Auto | Length::None) {
        height = height.max(resolve(style.min_height.clone(), font_px, ctx, available_width));
    }
    (width.max(0.0), height.max(0.0))
}

/// Load a decoded CSS `background-image` (url or gradient) from a style.
pub(crate) fn resolve_background_image(
    style: &ComputedStyle,
    ctx: &LayoutContext,
) -> Option<Rc<DecodedImage>> {
    let value = style.background_image.as_deref()?;
    let mut assets = ctx.assets.borrow_mut();
    if value.contains("gradient(") {
        // Gradient size is computed from box dimensions at render time;
        // store a placeholder marker image here (None), renderer generates it.
        return None;
    }
    let url = extract_urls(value).into_iter().next()?;
    assets.image(&url)
}

/// Fetch a fresh video frame for an element (called on each render frame).
pub(crate) fn current_video_frame(
    element: &html::Handle,
    width: u32,
    height: u32,
    ctx: &LayoutContext,
) -> Option<Rc<DecodedImage>> {
    let src = html::get_attribute(element, "src").or_else(|| {
        html::children(element)
            .into_iter()
            .find(|c| html::tag_name(c).as_deref() == Some("source"))
            .and_then(|c| html::get_attribute(&c, "src"))
    })?;
    ctx.assets.borrow_mut().video_frame(&src, width, height)
}
