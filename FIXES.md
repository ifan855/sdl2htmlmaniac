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
| **Always launched in landscape** | `android:screenOrientation="sensorLandscape"` | Removed — the system picks the orientation (portrait on phones) |
| Fonts | Android font locations not searched; generic families unmapped | `/system/fonts` + `/product/fonts` searched; `sans-serif` → Roboto, `serif` → NotoSerif, `monospace` → DroidSansMono |
| Interaction | No touch runtime wired to the real engine | Tap = hover + press + release (links, checkboxes, radios, `<select>`, `details` activate); drag scrolls and cancels the click; `:active`/`:hover` transitions run; text fields open the soft keyboard; back closes it or exits |

## Verification

```sh
cargo test                       # 81 tests, incl. the stuck-hover regressions
cargo build --release --bins     # desktop
./build-android.sh               # APK (CI does the same with cargo-ndk)
```
