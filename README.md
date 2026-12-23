# sdl2htmlmaniac

A work-in-progress HTML renderer written in Rust and drawn with SDL2. It parses HTML, computes a scoped CSS layout, and renders to a native window.

Linux is the primary development target. macOS and Windows code paths are present but have not been runtime-tested.

## Features

- HTML parsing with `html5ever`.
- CSS parsing for selectors, declarations, inline `<style>` blocks, and stylesheet files.
- CSS custom properties and inheritance.
- Box model, block layout, flexbox, and CSS Grid layout.
- SDL2 rendering for backgrounds, borders, and text.
- System font discovery and glyph rendering with `fontdue`; no online fonts.
- CSS value and style support for transitions, animations, and transforms.
- A JSON-based IPC protocol and the `shm-cli` utility.
- Command-based event listener types, without JavaScript.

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

Render an HTML file, optionally with an additional CSS file:

```sh
cargo run --bin sdl2htmlmaniac -- page.html styles.css
```

The renderer prints the IPC socket or pipe name when it starts.

## IPC CLI

Pass the renderer process ID to `shm-cli`:

```sh
cargo run --bin shm-cli -- <pid> ping
cargo run --bin shm-cli -- <pid> set-style '#myid' background-color red
cargo run --bin shm-cli -- <pid> set-style '.box' opacity 0.5
cargo run --bin shm-cli -- <pid> get-style '#myid'
cargo run --bin shm-cli -- <pid> get-rect '#myid'
```

On Unix, the default IPC name is `/tmp/shm-<pid>.sock`. Windows uses a named-pipe-based name derived from the PID.

**Current status:** the IPC protocol and CLI are implemented, but the renderer currently logs received commands instead of applying them to the live layout. Live style updates and event dispatch are still under development.

## Scope and limitations

- No JavaScript or WebGL.
- No browser scrollbars.
- HTML and CSS support is intentionally scoped; this is not a full browser.
- Windows and macOS support still needs validation.

## License

MIT
