# sdl2htmlmaniac — commit review & roadmap to "almost full HTML + heavy CSS"

Status snapshot of commit `cd78dd7` ("partial features", 26 files, +14,589 lines)
and the plan to finish the job.

---

## 1. What the last commit actually did

The whole repository is that one commit. It is not a sketch: it is a working,
self-contained HTML/CSS renderer in ~11.9k lines of Rust, split into eight
subsystems, wired together by an SDL2 window and a JSON IPC channel.

| Module | Lines | Responsibility |
| --- | --- | --- |
| `src/css/mod.rs` | 2346 | cascade, `ComputedStyle`, 114 property handlers, UA stylesheet |
| `src/css/parser.rs` | 1098 | stylesheet/selector/declaration parser, `@keyframes` |
| `src/css/values.rs` | 921 | lengths, colors, `calc()/min()/max()/clamp()`, transforms |
| `src/layout/mod.rs` | 1452 | block flow, flex, grid, positioning, box model |
| `src/layout/inline.rs` | 296 | inline formatting, line boxes, wrapping |
| `src/layout/table.rs` | 310 | table model |
| `src/layout/replaced.rs` | 250 | `img`/`svg`/`video`/`canvas`/`iframe` sizing |
| `src/render/mod.rs` | 942 | painting: rounded rects, gradients, shadows, transforms |
| `src/render/font.rs` | 664 | system font discovery + fontdue glyph cache |
| `src/assets/mod.rs` | 598 | raster images, SVG, gradients, libmpv video |
| `src/main.rs` | 1283 | event loop, hit-testing, IPC dispatch, screenshot mode |
| `src/ipc/`, `src/events/`, `src/animation/` | 976 | IPC protocol, listeners, transitions/keyframes |

### 1.1 CSS engine — further along than the commit message suggests

* **Selectors**: type, `.class`, `#id`, `*`, all attribute operators
  (`~= |= ^= $= *=`, bare `[attr]`), descendant/child/adjacent/general-sibling,
  compound, and `:first-child`, `:last-child`, `:nth-child(an+b|odd|even)`, `:not()`.
  Interactive states `:hover/:active/:focus/:focus-within/:focus-visible/:visited`
  are matched at runtime against the real pointer/focus state (`main.rs:977`).
* **Cascade**: specificity sort, `!important`, source order, inline `style`
  attribute, per-element animation/transition overrides, `var(--x, fallback)`
  with inheritance and lazy resolution.
* **Values**: hex 3/4/6/8, `rgb()/rgba()/hsl()/hsla()`, named colors,
  `px em rem % vw vh vmin vmax ch`, `calc()`, `min()`, `max()`, `clamp()`,
  transform function lists (`values.rs:326`, `:720`).
* **114 properties** land in `ComputedStyle` — box model, 1–4 value
  `border-radius` (including the `h / v` elliptical form, clamped to half the
  min dimension and painted with anti-aliased scanline spans), box-shadow,
  outline, gradients (`linear`/`radial` rendered to a bitmap by hand),
  `background-size/position/repeat`, flexbox (direction/wrap/justify/align/
  grow/shrink/basis/order), grid (template tracks, gaps, explicit placement),
  full font/text set, `transform` + `transform-origin`, `opacity`,
  `visibility`, `overflow`, `z-index`, `aspect-ratio`, `box-sizing`,
  `object-fit`, `list-style`, transitions and `@keyframes`.
* **UA stylesheet** already covers semantic elements, headings, lists, tables,
  forms, media, `[hidden]`, `audio:not([controls])`.

### 1.2 Images & SVG

`image` crate for raster (PNG/JPEG/GIF/WebP/BMP), `usvg` + `resvg` +
`tiny-skia` for SVG files, inline `<svg>` DOM subtrees (serialized and cached),
`data:` URLs, `width`/`height` attributes, `imagesize` for intrinsic sizing
without full decode, `object-fit: cover/contain/none/scale-down`, plus CSS
`background-image` (URL and gradients).

### 1.3 Video

`build.rs` probes for libmpv and only then defines `cfg(has_mpv)`, so the crate
builds on machines without mpv. When present, `assets::media::MpvVideo` drives
libmpv through the software-render API (`vo=libmpv`, `hwdec=no`, `keep-open`,
`loop-file=inf`), pulls RGBA frames per tick, reads intrinsic size from
`video-params`, shows `poster` until the first frame, defaults to 300×150,
and toggles pause on click (`main.rs:758`). Without mpv, stubs return `None`
and the poster/black box is shown.

### 1.4 Extras that ship with it

Offscreen render targets for subtree opacity + transforms, `--screenshot` BMP
output for headless/CI, a JSON IPC protocol (`set-style`, `set-attr`,
`get-style`, `get-rect`, `navigate`, `listen`, `remove-listener`) with a
`shm-cli` front-end — the "no JavaScript" replacement for behaviour.

---

## 2. The honest gap list

Everything below is *verified in the source*, not guessed. Ordered by how much
it hurts when you point the renderer at a real website.

### A. CSS that real sites are built with, missing today

| Gap | Evidence |
| --- | --- |
| `@media` is **skipped wholesale** — no responsive layouts at all | `parser.rs:239` |
| `::before` / `::after` never generated (`content` is parsed into `ComputedStyle` but nothing consumes it) | `css/mod.rs:1273`, no pseudo-element path in layout |
| Single `border_style` / `border_color` for all four sides; only `solid` renders (dashed/dotted exist in the parser, are painted as solid) | `css/mod.rs:293`, `render/mod.rs:357` |
| `float` / `clear` parsed, **never used by layout** (zero hits in `layout/`) | `css/mod.rs:1290` |
| `position: fixed` parsed but falls into the *relative* branch — it moves with the page instead of staying put | `layout/mod.rs:791` |
| No `position: sticky` | parser has 4 variants only |
| `gap`/`row-gap` only affect grid, not flex containers | `layout/mod.rs:1233` |
| No `text-shadow`, `filter`, `backdrop-filter`, `clip-path`, `border-image`, `mask` | no property handlers |
| No `background-clip` / `background-origin` / multiple background layers (one image slot) | `ComputedStyle.background_image: Option<String>` |
| No `object-position` (cover crops are centered) | `render/mod.rs:660` |
| No `text-overflow: ellipsis`, `word-break`, `overflow-wrap`, `hyphens`, `writing-mode`, `line-clamp` | text options struct |
| Grid: no `grid-template-areas`, no `auto-fill/auto-fit`, no `span`/line names, no `minmax()` tracks | `layout/mod.rs:1209` |

### B. HTML side

| Gap | Evidence |
| --- | --- |
| Tables have **no `colspan`/`rowspan`** — the single biggest "real page looks wrong" bug | zero hits repo-wide |
| `<input>` renders as a styled empty box: no text editing, caret, placeholder, or seed value; no checkbox/radio/range/select painting | `layout/replaced.rs:28` |
| `<select>/<option>` are `display: none` (from the UA sheet) — a dropdown is invisible | `css/mod.rs` UA sheet |
| `<details>/<summary>` looks right but does not toggle | no toggle command |
| `<progress>`/`<meter>` render as plain boxes (no bar/value painting) | UA sheet only |
| `<a href>` does nothing on click — no navigation, no `#fragment` scrolling, no `:target` | `main.rs:752` only handles `<video>` |
| `<picture>` / `srcset` / `<source media>` ignored (first `src` only) | `replaced.rs:28` |
| `<audio>` invisible (`audio:not([controls]) { display:none }`), no player chrome | UA sheet |
| `<iframe>`, `<embed>`, `<object>` are flat gray rectangles; `<canvas>` is a white rectangle | `replaced.rs:84` |

### C. Layout correctness

* Baseline alignment is an open `TODO` (`layout/mod.rs:1149`) — mixed font sizes
  on one line sit visibly wrong.
* Inline elements (`<span>`) break the line instead of flowing inside it
  (documented in the README) — this is the single most visible limitation for
  real markup.
* Margin collapsing is an approximation.

### D. Runtime

* No scrollbars and no scroll containers: `overflow: auto/scroll` clips but
  cannot be scrolled; the wheel only scrolls the page (`main.rs:400`).
* No keyboard input path at all — no typing, tab focus, Enter/Space activation.
* `cursor` is computed but never applied to the SDL cursor.

---

## 3. Plan

Thinking in terms of a **coverage target**, not a feature list: a modern
marketing page, a docs page and a dashboard should render pixel-plausibly, and
the CSS people reach for first (`border-radius`, `box-shadow`, `flex`, `grid`,
`@media`, `::before/::after`, gradients, `position: sticky`, `filter`) should
all work.

### Phase 0 — Build harness (blocked in this sandbox, fine locally)

* `cargo build && cargo test` green; record libmpv presence (feature is
  optional, so both paths must compile).
* Add a **golden-screenshot harness**: `--screenshot` already exists
  (`main.rs`), so a `tests/visual.rs` that renders `tests/fixtures/*.html`
  and compares BMP hashes gives regression safety for every phase below.
* Add fixture pages: landing page, docs page, form-heavy page, dashboard grid,
  image/SVG page, video page.

> This sandbox has no Rust toolchain and no route to `static.rust-lang.org` or
> the Debian mirrors, so compilation must happen on your machine. I will keep
> each phase compiling in isolation and flag anything I cannot verify.

### Phase 1 — CSS people actually design with (highest value per line)

1. `@media` support: `min-width`/`max-width`/`orientation`, evaluated against
   the viewport and re-evaluated on resize; `@supports` treated as true for
   implemented properties.
2. `::before` / `::after` generated boxes: synthesize a pseudo-element during
   style computation, feed it the existing `content` value, lay it out as a
   normal box (inline or block per `display`).
3. Per-side border style + color, and real `dashed` / `dotted` / `double` /
   `inset` / `outset` / `groove` / `ridge` painting per edge, honouring radii.
4. Elliptical corner radii (horizontal/vertical radii are parsed but painted
   as circular).
5. `text-shadow` (multi-layer) and `filter: grayscale/sepia/brightness/
   contrast/saturate/blur(px)` applied to the subtree render target.
6. `clip-path: inset()/circle()/ellipse()/polygon()` as a per-pixel mask on the
   same render target used for opacity.
7. `background-clip` / `background-origin` and **multiple background layers**
   (change `background_image` to an ordered layer list).
8. `object-position` (both axis keyword and length forms).
9. **Floats**: real `float: left/right` layout with `clear`, integrated into
   line-box construction — this is what makes blog/article markup work.
10. `position: fixed` (viewport-anchored, drawn after scroll offset) and
    `position: sticky` (anchor plus clamp within the parent's box).
11. Flex `gap`/`row-gap`/`column-gap`; `align-content: space-between/around`.
12. Grid `minmax()`, `auto-fill/auto-fit`, `span n`, `grid-template-areas` +
    `grid-area`.
13. `text-overflow: ellipsis`, `overflow-wrap: anywhere/break-word`,
    `word-break`, `-webkit-line-clamp`.

### Phase 2 — Text & inline flow correctness

* Baseline alignment (`TODO` at `layout/mod.rs:1149`).
* Inline `<span>`/`<a>`/`<code>` runs flowing *inside* line boxes with their
  own backgrounds, borders, padding and radii (replace the current
  "span becomes its own line" approximation).
* Font fallback chains (currently the first family or a global default),
  synthetic bold/italic for missing faces.
* `direction: rtl` and `writing-mode` at least for block direction.

### Phase 3 — HTML surface

* **Tables**: `colspan`/`rowspan` (real grid occupancy algorithm),
  `border-spacing`, `table-layout: fixed`, row/column backgrounds, `caption`.
* **Forms**: text inputs with caret, placeholder, selection and typing
  (`Event::TextInput`), checkboxes/radios that toggle, `range` sliders,
  `<select>` as a real popup list, `<textarea>` wrapping, `<label for>`,
  `:checked`/`:disabled`/`:focus` styling, `required`/`invalid`.
* `<details>/<summary>` toggling, `<dialog>` open/close, `<progress>`/`<meter>`
  value bars.
* **Anchors**: click navigates to local files, `#fragment` scrolls to the
  element, `:target` matches; back/forward via a small history stack.
* `<picture>` + `srcset` + `<source media>` selection.
* `<audio>` with a real player bar; `<video controls>` overlay.
* `<iframe>` / `<object>` rendering a nested document with its own layout tree,
  clipped and independently scrollable. `<embed>` loads images/SVG.

### Phase 4 — Scrolling & interaction

* Scroll containers for `overflow: auto/scroll` with painted scrollbars,
  wheel targeting the hovered container, `scrollIntoView` for anchors.
* Keyboard: tab focus order, per-field text editing, Enter/Space activation,
  arrow-key scrolling; `cursor` applied to the real SDL cursor.
* `scroll-snap` is optional, cheap once containers exist.

### Phase 5 — Images / SVG polish

* SVG: `resvg` resolution level, external `href`, `<use>` cross-references,
  `currentColor` inheritance from CSS `color`, `preserveAspectRatio`.
* Raster: proper bilinear scaling (currently nearest-neighbour), `image-rendering`.

### Phase 6 — Video

* Audio output, `autoplay`/`muted`/`loop`/`controls` attribute semantics,
  multiple concurrent videos, frame pacing (only re-decode when needed),
  seek bar in the controls overlay.

### Phase 7 — Verification

* Per-feature fixtures in the golden-screenshot suite.
* An element/property coverage matrix checked into `docs/` and updated as
  phases land, so "almost full HTML" stays measurable instead of vibes.
* A "real world" smoke set: a Bootstrap-ish landing page, a Tailwind-ish
  dashboard, a Markdown-rendered article with images and a table, a form page.

---

## 4. Recommended order of attack

1. **Phase 0 harness** (5 files) — without it every later change is blind.
2. **Phase 1 items 1–3** (`@media`, `::before/::after`, per-side borders) —
   biggest visual delta for the least architectural risk.
3. **Phase 2 inline flow** — unlocks every realistic DOM; floats land here.
4. **Phase 3 tables + forms** — the remaining "this isn't a browser" moments.
5. Everything else in phase order.

Each phase ends with `cargo test` plus new visual fixtures, and the README's
"Limitations" section is edited in the same commit that removes a limitation.
