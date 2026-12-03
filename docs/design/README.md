# Rustium DS

Rustium DS is the interface system for Rustium, a voxel model editor, and for the editor tools built around it (the Godot-fork editor, ProceduraSuite). It comes from the Rustium mock-ups (the viewport-first HUD, the settings modal, the splash screen and the tool-icon sheet). Its docked layout takes the *idea* of JetBrains Islands — every work area is its own rounded island on a shared frame — and makes it modular: any panel can be moved to any place, and the place decides how the panel lays itself out.

**v2.3** hardens the editor layer (see *Changes in 2.3*). **v2.2** added it: `Dock` (movable, splittable, floating, maximizable panels that adapt to where they sit), a tree that renames and drags, tab overflow and reordering, `Table`, `ContextMenu`, `Popover`, `ColorPicker`/`ColorField`, `CommandPalette`, `ScrollArea` and `FileName`. Tokens were cleaned up (one muted text tier, four radii, distinct raised and overlay surfaces, drag-and-drop tokens, interface scale), and every component now forwards refs and takes `className` and `style`.

## Principles

1. **The viewport is the product.** Panels are islands: docked on a `frame` with `space-6` gaps that are also the resize handles, or floating over the viewport with `shadow-island`. Nothing else gets a shadow or a gradient.
2. **The user owns the layout.** Any panel goes anywhere: next to another, into its tabs, along a window edge, or floating. Sizes the user sets are kept — switching tabs or moving a neighbour never resizes a group. Panels keep their state when they move.
3. **One accent, used once.** Rust orange (`accent`) fills the active tool, the primary button, progress, the unsaved dot and drop targets while dragging, and it is the keyboard focus ring (`focus-ring`, a deeper orange in Light). It is never text and never a large area at rest. Everything else that is “on” — selected rows, pressed toggles, switches, checkboxes — is neutral (`selected`, `text-primary`).
4. **Colour means an effect.** `tint-add` adds voxels and means success, `tint-remove` removes voxels and means error, `tint-edit` moves or measures, `tint-info` informs, `tint-warning` warns. Selection is colourless. The X, Y and Z axes reuse remove, add and info. Object and file icons are not coloured.
5. **Mono for data.** Numbers, file names, shortcuts, addresses and logs use Martian Mono at 87.5% width. Everything else uses Lato.

## Themes

| Theme | Notes |
| --- | --- |
| Dark (`dark`, default) | Rustium's own values: frame `#0b0d10`, islands `#111317`, raised `#171a1f`, overlays `#1c1f25`, viewport `#1a1d22`. |
| AMOLED (`amoled`) | True-black frame, viewport and fields. Islands `#07080a` with stronger borders. Shadows become rings, because black shadows disappear on black. |
| Light (`light`) | White islands on `#e3e6eb`. The accent, tints and focus ring are deeper to keep contrast. The viewport stays dark so voxel colours look the same in every theme, and everything drawn over it — HUD islands, floating panels — uses the Dark values (`rs-over-viewport`), so nothing white glares next to the colours being judged. |

State colours (`hover`, `hover-strong`, `selected`, `field`, borders, `drop-target`) are translucent layers, so the same token works on an island, a raised header or an overlay.

### Colour engine (OKLCH)

Every colour token is written in OKLCH (`oklch(L C H / alpha)`), so lightness steps look even across hues. The greys and the accent are not a list of fixed values: each theme is generated from three inputs, as in Linear.

| Input | What it drives | Default (Dark) |
| --- | --- | --- |
| Base: hue `h`, chroma `c` | every grey: frame, islands, raised, overlays, text, outlines and layers (they keep their lightness and take the base hue and a share of its chroma) | `h 264.3`, `c 0.0088` |
| Accent: lightness `l`, chroma `c`, hue `h` | `accent`, `accent-hover`, and everything that follows the accent (focus ring, drop targets) | `l 0.682`, `c 0.172`, `h 39.3` |
| Contrast: 0–100 | text lightness (`text-body`, `text-muted`, `text-disabled`) moves away from the islands, outlines and layers get stronger; 50 is the shipped set, 100 is high contrast | `50` |

`tokens.css` holds the values at the defaults. To change them at run time, call `RustiumDS.lch.theme(theme, { base, accent, contrast })` and set the returned CSS variables on the element that carries `data-theme` (in Light it also returns `--dk-*`, the same inputs on the Dark theme, for the HUD islands over the dark viewport). Keep the accent lightness per theme (only pass `h` and `c`) and contrast holds. `RustiumDS.lch.accents` lists the four presets. The formula and one row per token are in `tokens.json › color.engine`, so a Rust or Godot host can compute the same values.

Fixed colours stay fixed: the tints and axis colours, `danger`, `on-accent`, syntax colours, swatch edges and the colour-picker hue strip (which is sRGB on purpose: it picks sRGB voxel colours).

## Visual foundations

**Surfaces.** `frame` (window, gaps) → `island` (panels) → `raised` (object header, sticky table header) → `overlay` (menus, popovers, tooltips, toasts, the command palette — one step lighter than island in dark themes, so a menu over a panel reads as above it, with `border-overlay` and `shadow-overlay`).

**Selection.** `selected` marks the current row, tab or segment, always with `text-strong`. In Light, where a translucent layer on white is faint, selected rows, segments and file tiles also get a 1px `selected-edge` outline (3:1 against white); in the dark themes the edge is transparent. `selected-inactive` marks the active tab of groups without focus.

**Text.** Five tiers: `text-strong` (hovered, selected, names) → `text-primary` (things you act on) → `text-body` (running text, rows, logs) → `text-muted` (labels, units, chrome icons, overlines, placeholders, timestamps) → `text-disabled`. Every tier but disabled meets 4.5:1 on island, raised, overlay and selected in all themes; the one exception (muted on a selected row inside an overlay) is switched to `text-primary` by the components.

**Type.** Lato 12/15 is the base (`body`). Lato ships 400 and 700 here, so clickable text (`control`) is 400 in `text-primary` and current, selected or titled text is 700. `heading` 15 names the selected object, `title` 22 heads dialogs, `display` 46 is for the splash screen only. Martian Mono 11/15 (`mono`) is loaded at its 87.5% width instance, which keeps file names and numbers readable in narrow columns.

**Shape.** Four radii: `radius-badge` 4 (keys, checkboxes, segments), `radius-control` 7 (everything you click inside an island), `radius-island` 12 (islands, menus, popovers, toasts), `radius-dialog` 16. Nested radii follow *outer − padding − 1*.

**Size and scale.** Rows and fields 26px, buttons 32, tool tiles 44, island headers 40–44. Size, space, radius and type tokens are **named by their value at 100%**, like density-independent pixels: `space-12` is 12px at 100% and 18px at 150%. `data-scale="90|110|125|150|175|200"` on `<html>` (or a wrapper) scales them all together, rounded to whole pixels (Settings › Interface scale); every other size in `bundle.css` — switch, checkbox, thumbs, label column, popup widths, icons — is multiplied by `--ui-scale`, so nothing stays at 100%. Hairlines (1–2px) do not scale. The floor is 90%: below it body text would drop under 11px and 24px targets under 22px. `data-density="compact"` tightens rows, fields and buttons for small screens but keeps 24px targets.

**Colour token names.** Colour tokens have no prefix (`island`, `field`, `selected`, `text-muted`); every other family does (`space-`, `size-`, `radius-`, `fs-`, `lh-`, `duration-`, `easing-`, `z-`, `shadow-`). The `tint-*` names come from Rustium's voxel tools (add, remove, edit); for status in other apps use the `status-*` aliases (`status-success` = `tint-add`, `status-error` = `tint-remove`, `status-warning`, `status-info`). `text-warning` is an alias of `tint-warning`.

**Documents.** Script editors and other text documents in the centre sit on `document` (it follows the theme, unlike the 3D viewport) with `document-gutter` for line numbers and the current line, and colour code with `syntax-keyword`, `-type`, `-function`, `-string`, `-number` and `-comment` (all ≥4.5:1 on `document` in every theme).

**Motion.** 120ms for hover, 180ms for switches and popovers, 300ms for panels and dialogs, all on `easing-standard`. Two things overshoot, both small and physical: the active-tool tile (`easing-pop`) and the switch knob (`easing-switch`). Drop previews glide between targets. Everything stops under `prefers-reduced-motion`.

**Glass.** Optional. When the user turns on *Translucent panels*, floating islands use `island-glass` with `blur-glass`. Docked islands and overlays stay opaque.

## Layouts

- **Nothing sits on the bare viewport** except gizmos and `on-viewport-*` text (stats, labels). Controls always go in a floating island. That is what keeps the Light theme working on a dark viewport.
- **Viewport-first (Rustium).** The viewport fills the window. Floating islands sit `space-12` in from the edge: app and mode switcher (top left), tool options (top centre), history and view (top right), a vertical tool `Toolbar` (left), the Inspector (right), colour slots (bottom).
- **Docked (editor / Godot fork).** A top bar on `frame`, a `Dock` below it and a `StatusBar` at the bottom. The `Dock` holds the viewport in its centre and one `DockPanel` per module (Scene, FileSystem, Inspector, Output, Profiler…). Islands keep the layout ideas of JetBrains Islands — distinct rounded zones on a shared frame, one obvious active tab, gaps that are resize handles — and nothing of its palette.

### The dock

- **Moving.** Drag a tab. The layout does not move while you drag; the one target under the pointer is filled with `drop-target` and outlined in `drop-insert`, labelled with what will happen: *Add to tabs* (a tab strip or the middle of a group), *Split left/right/top/bottom* (the outer quarter of a group), *Dock … of the viewport*, *Dock at the … edge* (the outer 18px of the dock), or *Float* (empty viewport). Esc cancels.
- **Adapting.** A panel's content gets `data-placement` (`left`, `right`, `top`, `bottom`, `float`) and a `data-mode` derived from it: `tall` in a side column (or `wide` once a column is over 640px), `wide` in a top or bottom dock (or `tall` under 480px), `compact` in a small floating window; breakpoints have 24px of hysteresis, so nothing flickers while you drag a splitter. Content shows the right variant with `data-show` — the Scene is a tree in a column and a table at the bottom, the Inspector stacks its sections in a column and lays them side by side at the bottom, the FileSystem is a tree in a column and an icon grid when wide.
- **Minimum sizes.** No layout ever squeezes a panel below its `minWidth`/`minHeight` (or the viewport below 240×160). A drop that would — splitting a group that has no room — is offered as *No room to split · add to tabs*, or refused with a reason on the drag chip; splitters stop at the minimums; when the window shrinks, groups give way down to their minimum before the viewport does.
- **Sizing.** A new group opens at its panel's preferred size. Splitters are the gaps; drag them, use the arrow keys, or double-click to go back to the preferred size. Along each split it shares with docked groups the viewport keeps at least 40% (`minCenter`), and never less than 240×160; groups on several sides together can take more than 60% of the window. Floating windows stay over the viewport (never larger than it, stepping aside from HUD marked `data-dock-avoid`), move by their header with 8px snapping, resize from the corner and dock back where they came from. Sizes are stored at 100% and follow the interface scale.
- **Focus.** The group you are working in has the full `selected` tab and a `border-control` outline; other groups show their active tab in `selected-inactive`.
- **Keyboard.** Every drop target a drag offers is in the group's ⋯ menu (also on right-click of a tab): *Move to* › Left/Right/Bottom/Top dock or Floating window, *Add to group* › any other group or floating window, *Split with* › any group › left/right/above/below. Where the panel already is, or where there is no room, the entry is disabled and says why. Then Maximize (Ctrl `, or double-click a tab), Hide dock, Close. After a move, focus follows the panel to its tab in the new place, and the move is announced. F6 cycles focus between groups. With several docks on one page, shortcuts go to the dock that holds focus.
- **Hiding a side.** Ctrl B (left), Ctrl Alt B (right) and Ctrl J (bottom) collapse everything on that side of the viewport to a slim rail of panel icons at the window edge; click an icon or press the shortcut again to bring the side back as it was (`dockOps.toggleSide`). The shortcuts work wherever focus is and can be rebound (`keys`). Closed panels come back from a Window menu or the command palette (`dockOps.open` puts them on their `defaultSide`).
- **The centre is the document area.** It holds the viewport, script editors and other documents (as the app's own document tabs); tool panels dock around it, split it from the outside or float over it, but do not become document tabs. Floating windows live inside the app window; tearing a panel out into its own OS window is up to the host.
- **Saving.** The layout is plain JSON (`onLayoutChange(layout, reason)`); keep it per project, offer saved layouts and undo, and use `dockOps` (`open`, `close`, `dockToSide`, `float`, `fromSides`) for Window menus and resets. Any layout you pass in is repaired, never thrown on: unknown node types, empty groups, duplicate panels, bad float rectangles and a missing viewport are fixed. Panels in the layout with no mounted `DockPanel` are simply not drawn (the stored layout keeps them for when they come back).
- **Panel extras.** `DockPanel` takes a `badge` (a count with a tone, e.g. errors on the Output tab, read to screen readers), `actions` (buttons drawn in the group header while the panel is active) and `onCloseRequest` (return false to keep it open, e.g. to ask about unsaved work).

## Iconography

- **Interface icons:** Lucide outlines at 1.75 stroke in `currentColor`, through `RustiumDS.Icon` (names typed as `IconName`). Neutral by default; `tone` only when the icon states an outcome.
- **Tool icons:** `RustiumDS.ToolIcon`, Rustium's own set. A familiar object in outline says which tool it is; one filled part says what it does to voxels: add, remove, edit, select, or the current colour.

## Accessibility

- Contrast: see *Text* above. `border-control` and `focus-ring` meet 3:1 against island, and the accent meets 3:1 against frame and island, in every theme (the accent is a fill for non-text UI only). Focus is a 2px ring with a 2px gap, drawn inside where a strip clips (tabs).
- Targets are at least 24px: switches are 36×24 buttons around an 18px track, and tab close buttons, tree row actions, slider thumbs' tracks and the float resize grip are 24px; splitters are 6px gaps with a 12px hit area.
- Windows High Contrast (`forced-colors`) maps selection to `Highlight`, borders to `CanvasText` and keeps focus rings visible.
- Every component has its ARIA pattern and keyboard map in its guideline: Dock (F6, Ctrl `, Move to / Add to group / Split with menus, focus follows the moved panel, live announcements), Tabs (roving, Alt Shift ←/→ to reorder, Delete), Tree and Table (the same verbs in both: multi-select, F2 rename, Alt ↑/↓ move, drag to reorder or reparent, row actions, Shift F10), Menu (type-ahead, submenus), Select, Popover, Dialog and CommandPalette (focus trap and return), Splitter, ColorPicker (2D slider), Tooltip.
- Everything that can be done by dragging can be done by keyboard: moving panels to any drop target (Move to, Add to group, Split with), resizing (splitters, the float grip and corner), reordering tabs, tree rows and table rows.
- Colour is never the only signal: errors carry an icon and a hidden “Error:” prefix, the unsaved dot has hidden text, invalid fields need a message, drop targets carry a text label.

## Using this system

1. Install from the package (`package.json` exports `.`, `./tokens.css`, `./components.css`, `./base.css`; React 18+ is a peer dependency) or copy the files. Load `tokens.css` (generated from `tokens.json`; it includes `@font-face` for the bundled Lato 2.015 Regular and Bold, OFL — see `licenses/` — with URLs relative to the package root).
2. Load Martian Mono at 87.5% width: `https://fonts.googleapis.com/css2?family=Martian+Mono:wdth,wght@87.5,400;87.5,600&display=swap` (a desktop app should bundle the OFL files).
3. In a page: load React 18, `components/bundle.css`, then `components/bundle.js` — it defines `window.RustiumDS`. With a bundler: `import { Dock, Tree } from './components/index.mjs'` — an ES module build of the same source that imports `react`, `react-dom` and `react-dom/client` and exports every component by name. It is one module: importing one component brings the whole library (≈45 KB min + gzip), because the components share their helpers in one closure. Minified builds: `components/bundle.min.js`, `bundle.min.css`, `index.min.mjs`. Types are in `components/index.d.ts`.
   **Server rendering:** every component renders with `renderToString` without touching `window` or `document`. Content that lives in a layer on `document.body` — open dialogs, the command palette, menus, popovers, tooltips — and Dock panel bodies are portals, so they render nothing on the server and mount on the client.
4. Set `data-theme="dark" | "amoled" | "light"` on `<html>` — or on any wrapper, for an embedded editor or several themes on one page — and optionally `data-scale` and `data-density`. Popups render on `document.body` but copy the theme, scale and density of the place they open from, and those opened from a dialog stack above it. `bundle.css` styles only `.rs-*` elements; load `base.css` too if the whole page is the app (body font and colours, form-control font, a global focus ring). The accent is a user setting: point `--accent` and `--accent-hover` at `accent-cyan`, `accent-blue` or `accent-lime`; the focus ring and drop targets follow it, and `on-accent` reads on all four.
5. Every component but `Tooltip`, `ContextMenu` and `DockPanel` is a `forwardRef` (inputs forward to the focusable element); those three draw no element of their own — they wrap their child or portal into the dock — so they take no ref. All take `className` and `style` where they draw an element.
   **Labels and mixed values.** `label` is always the accessible name. It is drawn only where it is part of the control (Switch, Checkbox); for every other input it is not drawn — put the input in a `PropertyRow` to show one. For a multiple selection whose values disagree, every input takes `mixed`: number inputs (NumberField, Vec3Field, Slider) show “—”, word inputs (TextField, Select, ColorField, ResourceSlot) show “Mixed”, Checkbox shows a dash (`aria-checked=mixed`) and Segmented checks nothing. Every stateful component works controlled (`value` + `onChange`) or uncontrolled (`defaultValue`) — Switch and Checkbox included.
6. Popups (Select, Menu, Tooltip, Popover, Dialog, CommandPalette, drag ghosts) render into `document.body` and keep themselves on screen.
7. `tokens.json` is the source of truth; `tokens.dtcg.json` is the same set in the W3C Design Tokens format — a `core` set (sizes, type, motion) and one set per theme (`dark`, `amoled`, `light`) with colours and real shadow objects — for Style Dictionary, Tokens Studio or Figma.

## Known gaps

- The Rustium logo file is not in the system yet (it lives in the Rustium canvas and cannot be copied from there). Upload `rustium-logo.svg` to an **assets/Logos** group; until then the cover uses type only.
- Martian Mono is not bundled: the package was built offline and the font files could not be fetched. Load it from Google Fonts (step 2) or self-host the OFL files; until it loads, mono text falls back to `ui-monospace`, which is wider, so tight numeric columns may truncate sooner.
- Lato is bundled in 400 and 700 only; add Medium/Semibold from latofonts.com if you need 500/600.
- Floating panels float inside the window; tearing a panel out into its own OS window is up to the host app.

## Changes in 2.5

- All colour tokens are OKLCH, generated from base, accent and contrast (see Colour engine). `RustiumDS.lch` computes them at run time; `tokens.dtcg.json` writes them as `{ colorSpace: "oklch", components }`.
- Held modifiers light up in every shortcut on screen (menus, tooltips, the command palette, key hints): hold Ctrl and every `Ctrl+…` shows it.
- `CommandPalette` takes `anchor` to drop down from the control that opened it, like a menu that you can still type into.
- `Tabs` accepts a plain number as a badge.

## Changes in 2.3

- **Dock:** never squeezes a panel below its minimum (splits that do not fit become *add to tabs* or are refused with a reason); every drag target is in the keyboard menus (*Add to group*, *Split with*), current places are disabled, and focus follows the moved panel; any stored layout is repaired instead of crashing, and panels without a `DockPanel` are skipped; tab `badge`s, header `actions` and `onCloseRequest` on `DockPanel`; shortcuts belong to the focused dock; drag chips stay on screen and say why a drop is refused; renders on the server.
- **Table** has Tree's editing verbs: `onRename` (F2, double-click), `onMove` (Alt ↑/↓ and drag), `canDrop`, row `actions`.
- **PropertyRow** stacks label over control in containers under 260px, so narrow docks and small floats keep every label and a usable field.
- **Mixed values** on `Segmented`, `Slider` and `ResourceSlot` (the rest already had them).
- **New:** `StatusItem`, `FileTile` + `FileGrid`, `HudChip`, `CodeView`; `Tabs` `badge`; Menu items take a `hint`.
- **Layers:** popups copy the theme, scale and density of where they open and stack above a dialog they open from. **Package:** `package.json` with exports and peer dependencies; `bundle.css` no longer styles the page (see `base.css`). **Scale:** every size follows `--ui-scale`. **Inputs:** NumberField evaluates arithmetic (`2+3*2`) and rejects text visibly; Vec3Field, Tree and Table accept null data. Button `variant="link"`, row `tone` in Table.
- **Tokens:** `document`, `document-gutter`, `syntax-*`, `selected-edge`, `selected-blur` (selection in an unfocused list), `status-*` aliases, `size-filetile`; focus ring and drop target derived from the accent; Light `text-muted` darker; Light `selected`, `selected-inactive` and `scrollbar` are stronger; `text-warning` is an alias; interface scale starts at 90%, and compact density keeps 24px targets.
- **Package:** `tokens.css` and minified builds ship in the package.

## Changes in 2.2

- **New:** Dock + DockPanel + dockOps, Table (with tree rows), LogView, ContextMenu, Popover, ColorPicker, ColorField, CommandPalette, ScrollArea, FileName.
- **Long lists:** Tree and Table render only the rows in view above 150 rows (keyboard still reaches every row); LogView does the same for the log and follows new lines.
- **Inspector states:** `mixed` on every input for multiple selections (“—”, a dash in checkboxes, `aria-checked=mixed`), and `modified` + `onReset` on PropertyRow for a reset-to-default button. New `ResourceSlot` (drop, pick, open, clear a mesh/texture/script) and `Breadcrumb`.
- **Scrolling:** a soft `scroll-shadow` shows at whichever edge of a panel has more content; scrollbar thumbs are stronger (`scrollbar`).
- **Docks:** collapse a side to a rail (Ctrl B / Ctrl Alt B / Ctrl J, rebindable); a panel joining a smaller group grows it to its preferred size; floating windows keep 12px off the viewport edge; the maximize button is always visible; the tab-insertion bar is labelled like every other drop target.
- **Tree:** multi-select, rename (F2), drag and Alt ↑/↓ to move, row actions, context menu. **Tabs:** overflow menu, drag and Alt Shift ←/→ to reorder, `getTabProps`. **Toolbar:** `overflow` folds what does not fit into a ⋯ menu. **NumberField:** scrub by dragging anywhere on the field. **Menu:** type-ahead, check items. **Vec3Field:** one unit after the three fields. **Segmented:** sizes to content (`block` to stretch). **Splitter:** a visible grip at rest, `defaultSize`. **StatusBar:** never wraps. **Progress:** `tone="neutral"` for meters.
- **API:** every component forwards refs and takes `className`/`style`; Switch and Checkbox use `value`/`defaultValue` like everything else (`checked` still works), with a visible `label` and `hideLabel`; PropertyRow names Switch, Checkbox and ColorField automatically.
- **Tokens:** `text-subtle` merged into `text-muted`; radii reduced to four; `raised` and `overlay` are distinct surfaces; new `drop-target`, `drop-insert`, `splitter-hover`, `splitter-active`, `scrollbar`, `shadow-drag`, `z-toast`, `z-drag`, `ui-scale`; interface scale and compact density.

## Where the system departs from the mock

- **Light and AMOLED themes** are additions; the mock is dark only.
- **Warning colour and the info meaning:** `tint-warning` is borrowed from a paint swatch; in the mock `tint-info`'s colour is only the Z axis.
- **Glass** is opt-in here; the mock draws every HUD island as glass.
- **Settings controls** use the HUD values (neutral on-state, 26px fields, 12px) instead of the settings mock's accent switch and 30px fields, to keep one accent.
- **Small value changes:** island border 0.14 (mock 0.17), control border 0.36 (mock 0.32, raised to reach 3:1).
