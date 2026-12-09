# Theme plan

> [!NOTE]
> The earlier plan swapped Nano's palette for one new palette. That is on hold. Nano Tail gets selectable themes the way Animetail (and Mihon) do it, and the current Nano look stays available as one of them.

Large touchscreen layout notes are in [animetail-notes.md](animetail-notes.md). The taste profile in [`taste/oled-teal-reader`](../../taste/oled-teal-reader/index.html) turned out to be Animetail's **Tidal Wave** theme with **pure black** turned on, so it is the reference for that combination, not the only look.

## How Animetail does it

Reference: `/tmp/animetail-ref` at `88f6b47`, Apache-2.0. When theme values are ported, credit Animetail and Mihon in `README.md`.

- **Three settings** (`UiPreferences.kt`): theme mode (System by default, Light, or Dark), app theme (a named scheme), and a pure black toggle (off by default).
- **Each theme has a dark and a light scheme** (`presentation/theme/colorscheme/*ColorScheme.kt`, built on `BaseColorScheme`), using Material 3 roles.
- **Pure black** copies the dark scheme with background and surface `#000000`, text `#FFFFFF`, and surface containers `#0C0C0C` (lowest, low, default, also the nav bar), `#131313` (high), and `#1B1B1B` (highest). The nav bar never goes fully black because content scrolls behind it.
- **Role meanings** written in the schemes: `secondary` is the unread badge, `secondaryContainer` the nav selector pill and remaining progress, `onSecondaryContainer` the selected nav icon, `tertiary` the downloaded badge, `surfaceContainer` the nav bar.
- **Custom theme:** a seed color plus a palette style (Fidelity by default) generates both schemes.
- **Picker** (`AppThemePreferenceWidget.kt`): a horizontal row of mini app previews, 114 dp wide at 9:16, 17 dp outer radius, a 4 dp border on the selected one, 13 dp inner radius, with the theme name below.

## Roles for Nano Tail

Nano's color consts in `app/src/main.rs` map onto a smaller set of roles. Each theme supplies these for dark and light.

| Role | Replaces | Used for |
| --- | --- | --- |
| `background` | `BG` | window and library ground |
| `surface_container` | `PANEL_BG` | sidebar / rail, series panel, nav bar |
| `surface_container_high` | `SURFACE` | inputs, floating controls, scrubber pill |
| `surface_container_highest` | `HOVER` | hover and pressed fills |
| `outline_variant` | `BORDER`, `RULE` | panel edges and dividers |
| `outline` | `LINE` | chip outlines and hairlines |
| `on_surface` | `TEXT` | titles |
| `on_surface_variant` | `BODY`, `MUTED` | body text, secondary text |
| `on_surface_faint` | `FAINT` | placeholders and disabled text |
| `primary` | `ACCENT`, `ACCENT_TEXT` | active tabs, focus, scrubber, links |
| `secondary` / `on_secondary` | (new) | unread count badge |
| `secondary_container` / `on_secondary_container` | (new) | selected chips, active nav pill |
| `tertiary` / `on_tertiary` | (new) | downloaded badge |
| `error` | hardcoded reds | failures |

Usage today, to size the refactor: about 711 references to the 13 consts across the app, plus 10 hardcoded hex colors in `input.rs`, `manga.rs`, `history.rs`, and `sidebar.rs` (the sync status colors).

## Themes to ship first

1. **Classic**: today's Nano palette, so nothing changes for anyone who likes it. Dark uses the current consts (`BG #0D0C0B`, `ACCENT #FF4A2B`, and so on). Light needs to be designed.
2. **Tidal Wave**: ported from Animetail. With pure black on, it matches the taste profile.
3. **Default**: Mihon's blue scheme, ported.

More of Animetail's themes can be ported later as plain data (Midnight Dusk, Nord, Yotsuba, Strawberry Daiquiri, Green Apple, Lavender, Tako, Teal Turquoise, Yin Yang, Mocha, Tokyo Night, Monochrome, and others). A custom seed color theme needs Material color utilities in Rust (the `material-colors` crate is a candidate) and comes last.

## Settings

Add to `Prefs` in `store.rs`, all `#[serde(default)]`:
- `theme_mode`: `System` (default), `Light`, `Dark`. System follows `cx.window_appearance()` and updates through `window.observe_window_appearance`.
- `app_theme`: a theme id string, `"classic"` by default, so existing settings files keep today's look.
- `pure_black`: `false` by default.

The Appearance section in Settings gets the mode as a segmented control, the theme as a row of mini previews (Animetail's sizes scaled for desktop: about 120 px wide at 9:16), and the pure black toggle, which only shows while the resolved mode is dark.

## Density: Touch and Classic

This part of the earlier plan still stands and is independent of color. Add `density` to `Prefs` (`Touch` by default, `Classic` reproducing today's exact values), with helpers next to `zoom()` so layout code calls `pad()`, `gap()`, `target()` instead of file-local constants. UI zoom multiplies on top of either.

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

## UI rules from the deslop pass

- Section headings are plain sentence case in the sans face (14 px, weight 500, `on_surface_variant`). No uppercase monospace tags above sections.
- Monospace only for data that benefits from it: version numbers, key fingerprints, file paths, and numeric steppers.
- Badges only for changing or exceptional state, like new chapter counts, failures, or active syncs. No tag for the normal state.
- Animation only while work is actually running.
- Error and status copy describes what the user can do, not protocol details.
- `primary` marks active and focused controls only, never plain text.
- Themes change colors only. Spacing comes from density, and shape and type stay the same across themes.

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
The taste canvas covers Tidal Wave + pure black for the palette, type, reader chrome, scrubber, chips, tabs, cover cards, bottom bar, notification banner, and a settings popover. Still without a reference: the sidebar / rail, series panel and chapter rows, command palette, title bar, settings layout with segmented controls and dials, text input and context menus, and the download, extension, and tracking lists. Light schemes have no reference at all yet.

## Suggested order

1. Density setting with Classic values only, with no visible change.
2. Theme roles: replace the color consts with role lookups from a Classic dark theme, again with no visible change, and move the hardcoded hex colors onto roles.
3. Theme mode, pure black, and the Appearance settings, with Classic in dark and light.
4. Port Tidal Wave and Default, then the picker previews.
5. Fill in the Touch density values and tune on the touchscreen.
6. Work through the reader and layout gaps.
7. Later: more ported themes, then a custom seed color theme.
