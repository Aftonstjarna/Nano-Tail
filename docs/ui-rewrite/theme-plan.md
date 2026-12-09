# Theme reimplementation plan

The new look comes from the taste profile in [`taste/oled-teal-reader`](../../taste/oled-teal-reader/index.html). Open it in a browser and read its `:root` values and header rules before you change any UI. Large touchscreen layout notes are in [animetail-notes.md](animetail-notes.md).

## Where the theme is defined today

- Colors are `pub const` values in `app/src/main.rs`: `BG`, `PANEL_BG`, `SURFACE`, `HOVER`, `BORDER`, `RULE`, `LINE`, `TEXT`, `BODY`, `MUTED`, `FAINT`, `ACCENT`, `ACCENT_TEXT`. A few hardcoded `rgb(0x…)` values are scattered in `input.rs`, `manga.rs`, and `history.rs`.
- Every UI size goes through `u(v)` in `main.rs`, which multiplies by the UI zoom (0.7–2.0, saved as `zoom` in the store). Reader pages use real pixels.
- Spacing is a set of per-file `PAD` / `GAP` constants (see the Classic table below), plus inline `u(…)` values for control heights and radii.

## Colors: old to new

| Const | Old | New | Role in the taste profile |
| --- | --- | --- | --- |
| `BG` | `#0D0C0B` | `#000000` | OLED ground |
| `PANEL_BG` | `#11100E` | `#131313` | sheets, series panel |
| `SURFACE` | `#1A1816` | `#20282B` | floating controls, pills |
| `HOVER` | `#24211D` | `#1D2022` | hover fill on dark surfaces |
| `BORDER` | `#24211D` | `#26262A` | panel edges |
| `RULE` | `#1E1B18` | `#1B1B1E` | dividers inside panels |
| `LINE` | `#3A352F` | `#403F44` | chip outlines, tab hairlines |
| `TEXT` | `#EDE6D8` | `#FFFFFF` | titles |
| `BODY` | `#C9C1B3` | `#CACFD3` | headings, inactive nav |
| `MUTED` | `#A39C90` | `#9E9FA3` | subtitles, timestamps |
| `FAINT` | `#857E73` | `#6F7277` ≈ | placeholders (read by eye, not measured) |
| `ACCENT` | `#FF4A2B` | `#5BD4FF` | active tabs, scrubber, focus |
| `ACCENT_TEXT` | `#FF6A4D` | `#5BD4FF` | accent text |

New consts to add: `CHROME #070F12` (reader bars), `NAV #0C0C0C` (rail / bottom bar), `CONTAINER #004D61` and `ON_CONTAINER #BAF3FF` (selected chips, active nav pill), `MINT #93F6BD` (downloaded badge), `CORAL #F1BAB7` with ink `#5C1614` (count badges), `TOAST #1A1E21`.

Rules carried over from the taste profile: no drop shadows, Roboto 400/500 only, selected states use the container fill rather than the accent, transitions of about 180 ms on fill and ink only.

## Density setting: Touch (default) and Classic

Add `density` to `Prefs` in `store.rs` (`#[serde(default)]`, enum `Density { Touch, Classic }`, default `Touch`). Add a matching atomic and helpers in `main.rs` next to `zoom()`, so layout code calls something like `pad()`, `gap()`, `target()` instead of file-local constants. UI zoom stays independent and multiplies on top of either density.

Classic must reproduce today's values exactly, so anyone who prefers the current spacing can switch back and see no change.

| Token | Classic (current) | Touch (starting values, tune on a 15" panel) |
| --- | --- | --- |
| Page padding (library, catalog, saved, browse, history, global, settings) | 40 | 24 |
| Series panel padding (`manga.rs`) | 24 | 24 |
| Grid gap: library | 20 | 12 |
| Grid gap: catalog | 16 | 12 |
| Grid gap: saved, browse, history | 24 | 16 |
| Sidebar width, expanded / collapsed | 232 / 64 | rail 88, labels always shown |
| Series panel width | 440 | two panes, info pane up to 450 |
| Minimum touch target | 32–40 (varies) | 48 |
| List row height | varies | 56 |
| Chip height / radius | varies | 40 / 8 |
| Dial padding (`dial.rs`) | 6 | 10 |
| Reader page gaps (`PAGE_GAPS`) | 0 / 8 / 16 / 24 | unchanged |

Radii in use today, for reference: 4, 6, 8, 10, 12, 20. The taste profile uses 8 on chips and covers, 24 on sheet tops, and 999 on pills.

## Current gaps

### Reader and layout (from the Animetail notes, in priority order)
1. Vertical edge scrubber, with left/right choice and a height percent.
2. Tap zone presets plus a first-run overlay, defaulting to Right and left or Edge on large screens.
3. Reader settings as a centered dialog about 460 px wide.
4. Two-pane series details (info pane up to 450 px).
5. Navigation rail with 48 px targets, and an adaptive library grid (minimum column about 160–180 px).
6. Shift double pages, center margin, splitting wide spreads.
7. Configurable reader bottom bar.

### Theme coverage
The taste canvas covers the palette, type, reader chrome, scrubber, chips, tabs, cover cards, bottom bar, notification banner, and a settings popover. These Nano surfaces have no piece yet and need a decision during the rewrite:
- Sidebar / navigation rail (`sidebar.rs`) in its expanded and collapsed states
- Series panel and chapter list rows (`manga.rs`)
- Command palette (`palette.rs`)
- Title bar (`titlebar.rs`)
- Settings page layout (`settings.rs`), segmented controls (`segmented.rs`), dials (`dial.rs`)
- Text input (`input.rs`) and context menus (`menu.rs`)
- Download, extension, and tracking lists (`downloads.rs`, `extensions.rs`, `track.rs`)
- Scattered hardcoded colors in `input.rs`, `manga.rs`, `history.rs`, which should move to named consts

## UI rules from the deslop pass

- Section headings are plain sentence case in the sans face (14 px, weight 500, `BODY`). No uppercase monospace tags above sections.
- Monospace only for data that benefits from it: version numbers, key fingerprints, file paths, and numeric steppers.
- Badges only for changing or exceptional state, like new chapter counts, failures, or active syncs. No tag for the normal state (nothing like READ, SYNCED, or ACTIVE).
- Animation only while work is actually running (refresh spinners, the update sweep).
- Error and status copy describes what the user can do, not protocol details (no tokens, cursors, or sessions).
- Accent color marks active and focused controls only, never plain text.

## Suggested order

1. Add the density setting with Classic values only, and check that nothing moves (pure refactor).
2. Swap the color consts and add the new ones.
3. Fill in the Touch values and tune them on the touchscreen.
4. Work through the reader and layout gaps.
