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
            if tag == "input" && html::get_attribute(element, "type").as_deref() != Some("image") {
                return None;
            }
            let src = html::get_attribute(element, "src")?;
            let intrinsic = attr_size(element)
                .or_else(|| assets.intrinsic_size(&src).map(|(w, h)| (w as f32, h as f32)))
                .or_else(|| assets.image(&src).map(|img| (img.width as f32, img.height as f32)));
            let image = assets.image(&src);
            Some(ReplacedContent {
                intrinsic,
                image,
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
            })
        }
        "video" => {
            let src = html::get_attribute(element, "src").or_else(|| {
                html::children(element)
                    .into_iter()
                    .find(|c| html::tag_name(c).as_deref() == Some("source"))
                    .and_then(|c| html::get_attribute(&c, "src"))
            });
            let intrinsic = attr_size(element)
                .or_else(|| src.as_deref().and_then(|s| assets.intrinsic_size(s)).map(|(w, h)| (w as f32, h as f32)))
                .or_else(|| src.as_deref().and_then(|s| assets.video_intrinsic_size(s)).map(|(w, h)| (w as f32, h as f32)))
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
                })
        }
        "canvas" | "iframe" | "embed" | "object" => {
            let intrinsic = attr_size(element).unwrap_or((300.0, 150.0));
            let (w, h) = (intrinsic.0.max(1.0) as u32, intrinsic.1.max(1.0) as u32);
            let image = if tag == "canvas" {
                Some(Rc::new(DecodedImage::solid(w, h, Color::rgb(255, 255, 255))))
            } else {
                Some(Rc::new(DecodedImage::solid(w, h, Color::rgb(240, 240, 240))))
            };
            Some(ReplacedContent {
                intrinsic: Some(intrinsic),
                image,
            })
        }
        _ => {
            let _ = assets;
            None
        }
    }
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
