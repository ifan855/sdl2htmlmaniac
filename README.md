# sdl2htmlmaniac

A work-in-progress HTML renderer written in Rust and drawn with SDL2. It parses HTML, computes a scoped CSS layout, and renders to a native window.

Linux is the primary development target. macOS and Windows code paths are present but have not been runtime-tested.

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
- A JSON-based IPC protocol and the `shm-cli` utility. Commands are applied to the live page.
- Command-based event listeners: register a command that runs when an element receives an event — no JavaScript. The runtime emits mouse/pointer-style events (see below) and dispatches them by real CSS selector matching.
- Minimal built-in UA defaults (heading sizes, paragraph margins, `b`/`strong`/`i`/`em`).
- No-JavaScript form and media controls: checkbox/radio toggling, text inputs, `<select>` cycling through its options on click, and placeholder frames for `<audio>`, `<iframe>`, `<embed>` and `<object>`.
- A `--screenshot` mode that renders one frame to a BMP file, for headless use and CI.
- Accelerated drawing: the window asks SDL for a hardware renderer with vsync
  (falling back to the default backend), the loop sleeps only what is left of a
  60 Hz frame, and rasterised text lines are cached as GPU textures, so repeated
  frames (hover transitions, running animations) only blit instead of
  re-rasterising every glyph.

## Requirements

- Rust with Cargo.
- A C toolchain and platform build tools required by the bundled SDL2 dependency.
- System fonts installed for text rendering.

## Build

```sh
cargo build --bins
```

This produces two binaries:

- `sdl2htmlmaniac`: the renderer.
- `shm-cli`: the IPC command-line utility.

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

The renderer prints the IPC socket or pipe name when it starts.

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

The suite covers CSS value parsing (colors, lengths, times, easings, transforms), the stylesheet parser (selectors, attribute operators, `@keyframes`, comments, `!important`), style computation (specificity, variables with fallbacks, em/rem cascading, per-element overrides), events, the IPC protocol, and layout integration tests (block stacking, flex grow, grid implicit rows and gaps, hidden-element placement, text heights and wrapping).

## Scope and limitations

- No JavaScript or WebGL.
- No browser scrollbars.
- HTML and CSS support is intentionally scoped; this is not a full browser.
- Inline (`<span>`) content flows as its own line rather than wrapping around block siblings.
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
