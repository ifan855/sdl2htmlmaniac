# sdl2htmlmaniac

A work-in-progress HTML renderer written in Rust and drawn with SDL2. It parses HTML, computes a scoped CSS layout, and renders to a native window.

Linux is the primary development target. Android is supported with touch input. macOS and Windows code paths are present but have not been runtime-tested.

## Platforms

- **Linux** — primary target, full feature set
- **Android** — touch input, system fonts, APK build (Android 5.0+)

## Features

- HTML parsing with `html5ever`.
- CSS parsing for selectors, declarations, inline `<style>` blocks, and stylesheet files.
- CSS custom properties and inheritance.
- Box model, block layout, flexbox, and CSS Grid layout (with implicit rows and content-sized tracks).
- Auto heights from text content, with word wrapping. `line-height: normal` is
  derived from the real font metrics (ascent, descent, line gap), so a tall
  system font never makes lines collide.
- `@keyframes` animations and transitions that run live on the rendered page.
- SDL2 rendering for backgrounds, borders, and text (with `text-transform`, letter/word spacing, and `overflow` clipping).
- CSS effects: `filter` (blur, brightness, contrast, grayscale, sepia, invert, saturate, hue-rotate, drop-shadow), `backdrop-filter`, `clip-path` (inset, circle, ellipse, polygon), raster `mask-image`, `mix-blend-mode`, and decorated text lines (`text-decoration-style`, `-color`, `-thickness`, `text-underline-offset`).
- Multi-column layout: `column-count`, `column-width`, `column-gap`, `column-rule`, `column-fill`.
- Relational selectors: `:has(...)` alongside `:is()`, `:where()` and `:not()`.
- System font discovery and glyph rendering with `fontdue`; no online fonts.
- `<marquee>` with the classic attributes: `direction`, `behavior` (scroll / slide / alternate),
  `scrollamount`, `scrolldelay` (with the historical 60ms clamp unless `truespeed` is set),
  `loop` and CSS styling. The scroll position is a pure function of the clock, so marquees
  keep moving smoothly across relayouts.
- CSS custom properties cascade from the document element: `:root { --x: … }` variables are
  inherited by the whole tree, and `var(...)` references resolve anywhere inside a value
  (gradient stops, shadows, `calc()`), not only when they are the whole value.
- Missing images render a placeholder frame (with the `alt` text) instead of vanishing.
- `content` values decode CSS string escapes, so `content: "\2022"` paints a bullet
  glyph instead of literal backslash text; `<ins>` and every other phrasing element
  default to `display: inline` per the HTML spec.
- A JSON-based IPC protocol and the `shm-cli` utility. Commands are applied to the live page.
- Command-based event listeners: register a command that runs when an element receives an event — no JavaScript. The runtime emits mouse/pointer-style events (see below) and dispatches them by real CSS selector matching.
- Minimal built-in UA defaults (heading sizes, paragraph margins, `b`/`strong`/`i`/`em`).
- No-JavaScript form and media controls: checkbox/radio toggling, text inputs, `<select>` cycling through its options on click, and placeholder frames for `<audio>`, `<iframe>`, `<embed>` and `<object>`.
- A `--screenshot` mode that renders one frame to a BMP file, for headless use and CI.
- Fully GPU-composited drawing. The window asks SDL for a hardware renderer
  with vsync (falling back to the default backend with a loud warning), the
  loop sleeps only what is left of a 60 Hz frame, and the active backend name
  is printed at startup. Everything that used to touch CPU pixels per frame is
  now cached as GPU textures and drawn with single blits:
  - rasterised text lines (per text + style + shadow blur),
  - scaled / rounded images (per image + crop + size + radii),
  - rounded rectangles (a white coverage mask tinted with `SDL_SetColorMod`),
  - gradients (per CSS value + size),
  - layered box shadows, including `inset` rings (baked once per shape),
  - `filter` / `clip-path` / `mask-image` composites and `backdrop-filter`
    samples (recomputed only when the element, its size, its effects or the
    document change; subtrees containing `<video>` or `<marquee>` are never
    served from cache),
  - `<video>` frames through per-element streaming textures (paused video is
    one blit per frame).

  CPU pixel work still happens once per unique asset — on first paint or when
  its inputs change — after which the steady-state frame is pure GPU work.

- Browser-style invalidation. Animated properties split into two paths:
  paint-only changes (`opacity`, `transform`, colours, filters, shadows, …)
  are hot-swapped into the existing layout tree — no relayout, no cache
  invalidation — while geometry-affecting properties schedule a full relayout.
  Scrolling the document is a pure repaint (no relayout per wheel tick), and
  `:hover` transitions patch the tree directly. A page full of running
  animations therefore stays at 60 fps instead of relaying out the whole
  document every frame.
- Layout matches browsers on the core CSS boxes: `flex-basis`, `flex-wrap`,
  per-line cross sizing and `align-content: stretch` (definite sizes only),
  CSS 2.1 margin collapsing (including collapse-through parents and
  self-collapsing empty blocks), real line-box baselines from font metrics
  (mixed font sizes sit on one baseline), `position: fixed` out of flow,
  `position: relative` visual-only shifts, full-width blocks beside floats,
  and `border-spacing` with outer-edge gaps.
- Fonts resolve the way Linux browsers do: `fontconfig` (`fc-match`) is the
  primary resolver, with per-weight face selection and metric aliases
  (Arial → Liberation Sans). `font-family` lists walk their candidates in
  order, so `"Liberation Sans", Arial, sans-serif` means the same thing it
  does in Firefox.

## Requirements

- Rust with Cargo.
- A C toolchain and platform build tools required by the bundled SDL2 dependency.
- System fonts installed for text rendering.

## Build

### Linux

```sh
cargo build --bins
```

For day-to-day use build the optimised binary — the renderer's hot paths
(style resolution, text measurement, GPU cache bookkeeping) benefit heavily
from LTO, and animations run several times faster than in a debug build:

```sh
cargo build --release --bins
```

This produces two binaries:

- `sdl2htmlmaniac`: the renderer.
- `shm-cli`: the IPC command-line utility.

### Android

Prerequisites:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cargo install cargo-ndk
```

Build the APK:

```sh
./build-android.sh
```

Or manually:

```sh
# Build Rust native library
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86 -t x86_64 --platform 21 build --release

# Build APK
cd android && gradle assembleDebug
```

The APK is debug-signed and installable on Android 5.0+ devices.

### Android runtime

The app boots into the embedded feature tour (the APK has no filesystem
page to load). It follows the device orientation — nothing forces
landscape — and the stock SDL2 Java glue (`org.libsdl.app.SDLActivity`)
starts the Rust runtime through the standard `SDL_main` export, so
surface, input and audio lifecycles are handled by SDL itself.

## Android Touch Features

The Android entry point drives the same [`App`] runtime as the desktop
window, with finger events mapped to pointer semantics:

- **Tap**: hover + press + release — activates links, checkboxes, radios,
  `<select>` cycling and `details`/`summary` disclosure, exactly like a
  desktop click
- **Drag**: scrolls the document; releasing after a drag never clicks
  through (drag detection cancels the click)
- **CSS `:active`**: applied while a finger is down, with transitions
- **Text fields**: focusing an input opens the soft keyboard; the back
  button closes it, and pressing back elsewhere exits the app
- **Animations/transitions/hover**: full engine parity with the desktop
  build (keyframes, transitions, `:hover` chains)

## Run

Start the built-in demo:

```sh
cargo run --bin sdl2htmlmaniac -- --demo
```

`--demo` opens the feature tour in `assets/demo.html` (embedded into the binary
at build time): flexbox, grid, multi-column text, gradients, radius, shadows,
filters, backdrop blur, blend modes, clip paths, transforms, transitions,
`@keyframes`, tables, forms and inline SVG. Edit that file to change the demo.

Render an HTML file, optionally with an additional CSS file:

```sh
cargo run --bin sdl2htmlmaniac -- page.html styles.css
```

Render one frame to a file without opening an interactive window (e.g. for CI):

```sh
SDL_VIDEODRIVER=dummy cargo run --bin sdl2htmlmaniac -- --demo --screenshot out.bmp
```

Useful screenshot options:

- `--window WxH` overrides the initial window size (e.g. `--window 1180x6000`
  for a full-page capture).
- `--wait-ms N` settles animations and video players for `N` milliseconds before
  the frame is captured, so keyframes and video frames are mid-flight.
- `--profile N` runs the live loop for N frames and prints frame-time
  statistics (mean / p95 / max) plus relayout counts, for headless
  performance checks of animations, scrolling and hover.

The renderer prints the IPC socket or pipe name and the active SDL render
backend when it starts.

## IPC CLI

The renderer applies commands to the live page: styles are re-cascaded and the layout is recomputed. Elements with a matching `transition` animate to their new value.

Pass the renderer process ID to `shm-cli`:

```sh
cargo run --bin shm-cli -- <pid> ping
cargo run --bin shm-cli -- <pid> set-style '#myid' background-color red
cargo run --bin shm-cli -- <pid> set-style '.box' opacity 0.5
cargo run --bin shm-cli -- <pid> set-style '.box' display none
cargo run --bin shm-cli -- <pid> get-style '#myid'
cargo run --bin shm-cli -- <pid> get-rect '#myid'
cargo run --bin shm-cli -- <pid> set-attr '#myid' data-state active
cargo run --bin shm-cli -- <pid> navigate other-page.html
cargo run --bin shm-cli -- <pid> listen '.box' click set-style '.box' background-color gold
cargo run --bin shm-cli -- <pid> listen '.box' mouseenter set-style '.box' background-color gold
cargo run --bin shm-cli -- <pid> remove-listener '.box' click
```

`listen` registers a command that runs whenever the element matching the selector receives the named event — with real selector matching (ids, classes, tag names, compounds).

Supported runtime events (dispatched to listeners): `click`, `dblclick`, `mousedown`, `mouseup`, `mousemove`, `mouseenter`, `mouseleave`, `mouseover`, `mouseout`, `wheel`, `contextmenu`, `dragstart`, `drag`, `dragend`, `focus`, `blur`. CSS `:hover`, `:active`, and `:focus` pseudo-class rules are also applied by the runtime.

On Unix, the IPC name is `/tmp/shm-<pid>.sock`. Windows uses a named pipe derived from the PID.

## Testing

```sh
cargo test
```

The suite covers CSS value parsing (colors, lengths, times, easings, transforms), the stylesheet parser (selectors, attribute operators, `@keyframes`, comments, `!important`), style computation (specificity, `:root` variable inheritance, nested `var()` substitution, em/rem cascading, per-element overrides, animation value round-trips), events, the IPC protocol, layout integration tests (block stacking, flex grow, grid implicit rows and gaps, hidden-element placement, text heights and wrapping), and — when built with the default `media-mpv` feature — a libmpv smoke test that decodes a real frame.

## Scope and limitations

- No JavaScript or WebGL.
- No browser scrollbars.
- HTML and CSS support is intentionally scoped; this is not a full browser.
- Inline (`<span>`) content shrinks to fit like a single box; long inline
  content is not fragmented across the parent's lines.
- Block layout has simplified margin collapsing (adjacent positive vertical margins collapse); not full CSS margin-collapsing semantics.
- `opacity` and `transform` composite the element's subtree through an offscreen texture when the renderer supports render targets; otherwise they fall back to per-paint alpha.
- Multi-column containers balance columns at block granularity (boxes are not fragmented mid-line).
- `@container` queries are evaluated against the viewport, not the container's inline size.
- `:hover` applies to the pointer's element and all of its ancestors (so a card stays hovered while a child is under the pointer), and rules such as `.card:hover .title` restyle descendants.
- Transitions interpolate colours, lengths, numbers and `transform`/`filter` function lists (including `none` as the identity); other values still swap at the midpoint.
- Inline boxes align their text baseline with the line box, and single-line text is centred inside a taller line box (`line-height` half-leading).
- Event model is simplified (no capture/bubble phases, no full pointer event spec).
- Windows and macOS support still needs validation.

## License

MIT
