# The interface follows Rustium DS: tokens generated from `tokens.json`, colours computed in OKLCH, no dock

The interface design lives in `docs/design/` (Rustium DS 2.5: `tokens.json`, component guidelines in `api/`, and the mock-up screens). `scripts/gen_tokens.py` turns `tokens.json` into `crates/rustium-app/src/theme/tokens_gen.rs`: one `Token` per colour, the recipe of each (a grey from the base hue and chroma, an accent offset, a fixed colour, an alias) and the lengths, type sizes and times at 100 % scale. At run time `theme::Tokens::new(theme, inputs)` evaluates the recipes for Dark, AMOLED or Light from the user's base, accent and contrast, converts OKLCH to sRGB and clips to the gamut, and `apply_style` hands them to egui. The HUD reads colours through `theme::text()`, `theme::border()` and the like, never literals; a test keeps new files from adding any. A second test compares every value in `tokens.json` with what the engine computes at the defaults, and another checks the contrast of text and outlines in all themes at contrast settings 0, 50 and 100.

## Considered Options

- **Copy the hex values into `theme.rs`**: quickest, but the Settings sliders (base hue and tint, accent hue, contrast) and the Light theme need the formulas, and copies drift from the design source.
- **Build `tokens_gen.rs` in `build.rs`**: always current, but the build would depend on Python or a JSON parser in the build graph, and the generated file would be invisible in review. A checked-in generated file and `scripts/gen_tokens.py --check` for CI keep it reviewable.
- **Adopt the DS `Dock`** (movable, splittable panels): it fits the editor built on the Godot fork, not Rustium, whose layout is the viewport with floating islands. The DS says the same, and its Dock components are out of scope here.
- **Use the web components directly (an embedded web view)**: would give the exact look, but not in the browser build's single canvas, and not for the 3D overlays.

## Consequences

- Fonts: Lato stays. Martian Mono (87.5 % width) is the DS mono face; its files are not bundled with the DS, so JetBrains Mono stays until they are added to `assets/fonts` (OFL).
- Light keeps a dark viewport, so what is drawn over the 3D view needs the Dark values; `Tokens::new(Theme::Dark, ..)` provides them.
- Panels not yet moved to tokens are listed in `LITERAL_COLOURS` in `theme/mod.rs`; each leaves the list when its literals are gone.
- Changing `tokens.json` means running `python3 scripts/gen_tokens.py` and committing the result.
