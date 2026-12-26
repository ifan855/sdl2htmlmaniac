# Renderer fixes — visual analysis vs Firefox

Every item below was reproduced headlessly (`--screenshot`), fixed, and
re-verified against the same capture. Commit `db1b6e8` covers the desktop
rendering items; commit `a9f39ca` covers Android.

## Desktop rendering (compared side-by-side with Firefox on `assets/demo.html`)

| # | Symptom in the screenshots | Root cause | Fix |
|---|---|---|---|
| 1 | `grid-column: span 2` tile occupied one cell; Firefox re-flowed the grid around it | `grid-column`/`grid-row` declarations were only applied when the CSS value parsed as a string — `span 2` is a keyword + number and was dropped | Render the whole declaration value for grid placement properties |
| 2 | Multi-column text broke only at paragraph boundaries; Firefox split the second paragraph mid-way | `columnize` moved whole blocks only | Fragment a paragraph's line boxes at the column break and continue at the top of the next column |
| 3 | Window title showed `sdl2htmlmaniac â€" feature tour` (mojibake) | SDL surfaces the UTF-8 em dash through a Latin-1 title path on some builds | Window titles transliterated to ASCII (`ascii_title`); the document `<title>` also now drives the window title |
| 4 | Keyframes spinner rendered as a rotated **square** (diamond) instead of a circle | Borders with per-side colours (`border-top-color`) fell back to straight-edge painting, ignoring `border-radius` | All rounded borders paint through cached per-side ring masks; corner pixels split along the browser's diagonal |
| 5 | "accent glow" / "inset ring" swatches and the hero title glow were flat; hovered card glow weaker than Firefox | (a) shadow colour parsing split `rgba(…)` on spaces → every glow rendered default black; (b) the shadow coverage falloff was far steeper than a browser's; (c) inset shadows were painted *before* the background and covered; (d) effect captures clipped the shadow at the border box | Paren-aware shadow tokenisation; premultiplied Gaussian-approximation blur for shadow/text-shadow/filter blurs; inset shadows above the background; transform captures padded by the shadow extent |
| 6 | "soft shadow"/"accent glow" labels hugged the top of the 84px swatches | Text centring was capped at 3× the font size | Explicit `line-height` centres the ink inside every line slot |
| 7 | First marquee wrapped to two lines instead of scrolling one | The inline flow ignored `white-space: nowrap` | `nowrap`/`pre` runs never wrap; overflow is clipped by the marquee |
| 8 | `@keyframes` pill clipped at the stage edge | Flex auto base size = text width only; padding/border missing | Content-based flex base includes padding and border |
| 9 | Text inputs / select / textarea / progress / meter painted no boxes | Percentage widths on inline-level replaced elements resolved against a zero-width rect | Percentages on inline boxes resolve against the line's available width |
| 10 | `fieldset` legends overlapped the first label; inputs spilled past the fieldset | (a) UA rule floated the legend over the content; (b) trailing whitespace between `</label>` and an `<input>` created a phantom strut-height line; (c) grid rows sized items with a text-metric estimate that cannot see nested blocks | Legend straddles the top border like a browser; collapsible trailing whitespace dropped at flush; grid auto-rows probe real item heights |
| 11 | "Secondary" button rendered with the primary gradient | `background: transparent` never reset `background-image` | The `background` shorthand resets sub-properties first (per CSS §8) |
| 12 | The "Transform on hover" card lifted, scaled, and **stayed big** after the pointer left | A `transform: none` paint override was ignored (`none` parses as `Length::None`, skipped by the transform branch), so the tree never returned to the base value | Any value form resets the transform; regression test `hover_unhover_reverts_transform` + `override_reset_transform_none` |

## Android

| Symptom | Root cause | Fix |
|---|---|---|
| **Crash on launch with nothing shown** | The Java side was a 58-line stub: a `native void nativeInit()` called SDL video init on the UI thread with none of SDL's Java surface/input/audio glue, and the cdylib exported **no `SDL_main`** — SDL aborted before drawing anything | Stock SDL 2.32.4 Java glue (SDLActivity, SDLSurface, SDLAudioManager, SDLControllerManager, HIDDevice*) with `getLibraries()` loading `libsdl2htmlmaniac.so`; the cdylib now exports `SDL_main` and runs the full `App` runtime on SDL's own thread |
| **Still crashed right after launch (glue/natives mismatch)** | The Java glue ships SDL 2.32.4's `SDLAudioManager`, which registers an `AudioDeviceCallback` during `SDL.setContext()` at startup; the callback fires immediately and calls the JNI natives `addAudioDevice`/`removeAudioDevice`. The `sdl2 = 0.38` crate bundles **SDL 2.26.4**, which does not register those methods (they were added in SDL 2.28) → `java.lang.UnsatisfiedLinkError` seconds after launch | Upgraded to `sdl2 = 0.39`, which bundles SDL **2.32.10** — the same 2.32 family as the Java glue. The full JNI surface (every `native…`/`onNative…` method the glue declares) is registered again. Verified end-to-end: the cdylib exports `SDL_main`, needs only `libSDL2.so`, and `gradle assembleDebug` produces an APK containing `lib/<abi>/libSDL2.so` + `libsdl2htmlmaniac.so` + the glue dex |
| **Touch coordinates stale after rotation** | Finger events converted normalised 0–1 coordinates with the viewport size captured once at startup | Finger → pixel conversion reads the *current* viewport; resize/rotation re-queries the logical size and device pixel ratio |

## This round — animation, sharpness, rounded tables

| # | Symptom | Root cause | Fix |
|---|---|---|---|
| 1 | "Transform on hover" transformed but **did not animate** — it snapped halfway through the transition | The engine serialises a uniform `scale(1.015)` as the two-argument `scale(1.015, 1.015)`; the transition interpolator split function arguments on whitespace only, so `"1, 1"` stayed one token, numeric parsing failed, and `none → translateY(-7px) scale(1.015, 1.015)` fell back to "swap at 50%" | Function arguments are now split on commas and whitespace and interpolated pairwise (`interpolate_fn_args`), with CSS argument padding (`scale(x)` ≡ `scale(x, x)`, `translate(x)` ≡ `translate(x, 0)`, `skew(x)` ≡ `skew(x, 0)`). Regression tests: `interpolate_none_to_two_arg_scale`, `interpolate_arg_count_padding`, `hover_lift_transition_interpolates_forward_and_back` |
| 2 | UI looked soft/jagged next to a browser | (a) Rounded-rect fill masks and border rings were hard 0/255 coverage — every corner was a stair-step; (b) no HiDPI awareness: on scaled Wayland/macOS/Windows setups the OS stretched the 1× window | Both coverage surfaces are antialiased (4×4 per-pixel supersampling of the rounded-rect distance) and rasterised at device resolution; the window is created with `SDL_WINDOW_ALLOW_HIGHDPI` and the renderer scales drawing by the device pixel ratio (`render::apply_device_pixel_ratio`), with glyphs rasterised at `font-size × dpr` and blitted 1:1 — text is as sharp as a browser's on any display scale |
| 3 | Table corners did not render properly with `border-radius` — square header/cell corners painted over the rounded corner | SDL can only clip rectangles: descendants of a rounded box were clipped (at best) to the padding-box *rectangle*, so `.table-wrap { border-radius: 14px; overflow: hidden }` and radius'd tables showed square corners covering the curve | Boxes with radii that clip content (`overflow: hidden/scroll/auto`, or tables — browsers clip cells at the table's rounded corners) render their children into an offscreen target and mask it with the rounded padding-box coverage (inner radius reduced by the border widths, per CSS Backgrounds §5.5), then composite it over the painted background/border |

## This round — Android CI, blur(0) hover, straight polygon clips

| Symptom | Root cause | Fix |
|---|---|---|
| **Android CI red: `sdl2-sys` fails to compile with 24× E0080 on armeabi-v7a** (`attempt to compute 60_usize - 96_usize, which would overflow`) | The `sdl2 = 0.39` upgrade switched sdl2-sys to pregenerated bindings whose struct-size assertions were generated on a 64-bit host: `["Size of SDL_Surface"][size_of::<SDL_Surface>() - 96usize]` is a compile-time const check. On 32-bit ABIs (armeabi-v7a, x86) pointers shrink — SDL_Surface is 60 bytes there — and the assertion underflows to E0080. `sdl2 = 0.38` got away with it because its layout checks lived in `#[cfg(test)]` code that `cargo build` never compiles | Android now builds sdl2-sys with `use-bindgen` (Cargo.toml): the crate's build script generates the bindings per target (it passes `-target` when cross-compiling, and cargo-ndk exports the NDK sysroot through `BINDGEN_EXTRA_CLANG_ARGS_<triple>`), so every ABI asserts its own layout — the generated armv7 file asserts `size_of::<SDL_Surface>() - 60usize`. CI installs `libclang-dev` for bindgen. Verified locally: `cargo ndk -t <abi> --platform 21 build --release` succeeds for all four ABIs, each producing `libSDL2.so` + `libsdl2htmlmaniac.so` |
| **`.fx-blur` tile does not unblur on hover** — `:hover { filter: blur(0) }` looks identical to the base `blur(2px)` | `apply_filter_buffer` clamped the box-blur radius to a minimum of 1: `blur(2px)` → radius 1 and `blur(0)` → radius 1, so both states rendered exactly the same blur and no transition could sharpen the tile | `blur(0)` — any amount whose radius rounds to zero — is now a no-op, and sub-pixel amounts fade a 1px blur by the fractional radius so the transition to `blur(0)` sharpens continuously instead of snapping. Regression tests: `blur_zero_is_a_no_op`, `sub_pixel_blur_fades_smoothly` |
| **`.fx-clip-poly` diagonal jagged, does not read as a straight line** | `apply_clip_path_mask` kept or dropped each pixel by a point test at the pixel centre — a hard 0/255 edge. On a shallow diagonal (`0 0 → 100% 12%`) the boundary jumps one full pixel per row: a stair-step that looks like a bent, jagged edge | Clip masks are antialiased the same way as the rounded-rect masks: boundary pixels get 4×4 supersampled fractional coverage, deep-in/deep-out pixels take a five-point probe fast path (exact for convex shapes; non-convex polygons always supersample). `inset(… round …)` now also honours its radius instead of ignoring it. Regression test: `polygon_clip_diagonal_is_straight_and_antialiased`. Verified with a headless `--screenshot` of the fx tiles |

## Verification

```sh
cargo test                       # 88 tests, incl. the blur(0) and clip-path coverage regressions
cargo build --release --bins     # desktop
./build-android.sh               # APK (CI does the same with cargo-ndk)
```
