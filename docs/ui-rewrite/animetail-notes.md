# Animetail reference notes for the large touchscreen UI rewrite

Reference: [Animetailapp/Animetail](https://github.com/Animetailapp/Animetail) at `88f6b47` (2026-12-09), an Aniyomi / Mihon / TachiyomiSY fork, Apache-2.0. A shallow clone is in `/tmp/animetail-ref`.

Use this for ideas and measured values only. Nano is Rust + GPUI, so nothing gets copied as code. If we port specific logic (tap regions, dual page pairing), credit Animetail in `README.md`.

Target: 15 inch and larger touchscreens, landscape first, with portrait (rotated monitor) still working. At 100% scaling on a 15.6" 1080p panel, 1 logical px is about 0.18 mm, close to one Android dp (about 0.16 mm), so Animetail's dp values carry over to GPUI px roughly 1:1. The same holds for 4K 15" panels at 200%.

## 1. Breakpoints

| Animetail | Value | Meaning for Nano |
| --- | --- | --- |
| `isTabletUi()` | smallest width ≥ 720 dp | A 15"+ screen always passes this, in both orientations. Design for this layout first. |
| `isMediumWidthWindow()` | width > 600 dp | Only matters for small windows on a desktop. |
| `isExpandedWidthWindow()` | width > 840 dp | Default case for us in landscape. |

Files: `presentation-core/.../mihon/presentation/core/util/WindowSize.kt`, `app/.../mihon/core/designsystem/utils/WindowSize.kt`.

## 2. App shell

- **Navigation rail instead of a bottom bar** on tablets (`ui/home/HomeScreen.kt`: `NavigationRail` when `isTabletUi()`, `NavigationBar` otherwise). Nano already has `sidebar.rs`. Keep a vertical rail with 48 px+ targets and labels shown at all times.
- **Library grid:** `GridCells.Adaptive(128.dp)` by default, or a fixed column count set by the user (`LazyLibraryGrid.kt`). On 15", an adaptive minimum of about 160–180 px gives readable covers without huge gaps.
- **Series details uses two panes** (`TwoPanelBox.kt`, `MangaScreenLargeImpl`). The left info pane is `min(width / 2, 450 dp)`, and the chapter list on the right fills the rest. Nano's `manga.rs` is a single column today, so this is a direct candidate.

## 3. Sheets become centered dialogs

`AdaptiveSheet.kt` (core + app):
- Tablet: a centered `Surface`, `requiredWidthIn(max = 460.dp)`, 16 dp vertical padding, `extraLarge` shape (28 dp radius), `surfaceContainerHigh` color. Tapping the scrim dismisses it, with an alpha fade in and out.
- Phone: a draggable bottom sheet with a 56 dp positional threshold.
- The reader settings dialog (`presentation/reader/settings/ReaderSettingsDialog.kt`: Reading mode / General / Color filter tabs) uses it. On a 15" landscape screen a bottom sheet across the whole width is wasted space. Use a centered panel about 460 px wide, or anchor it to the side the user tapped from.

## 4. Reader chrome

Files: `presentation/reader/appbars/ReaderAppBars.kt`, `BottomReaderBar.kt`, `components/ChapterNavigator.kt`, `ui/reader/ReaderActivity.kt`.

- **Show and hide:** both bars slide in from their edge with a 200 ms tween and fade with a 150 ms tween.
- **Bar color:** `surfaceColorAtElevation(3.dp)` at alpha 0.9 in dark mode (0.95 in light). The chapter navigator pill and its buttons use the same color, so the chrome reads as one layer.
- **Chapter navigator:** a filled previous-chapter icon button, a slider inside a pill (24 dp radius, 16 dp horizontal padding, 8 dp slider padding), then a filled next-chapter button. The outer padding along the main axis is 24 dp on tablets and 8 dp on phones.
  - The current page label reserves the width of the total page count with an invisible copy, so the slider doesn't shift when the page number gains a digit. Nano's scrubber should do the same.
  - A haptic tick fires on every page change while dragging. Desktop has no haptics, so a small visual tick on the thumb would stand in for it.
  - Direction follows the viewer: the right-to-left pager flips the slider no matter the system locale.
- **Vertical navigator (most useful for large screens):** a preference picks which reading modes get it (`verticalNavigator`, empty by default), which edge (`verticalNavigatorOnLeft`, false by default), and its height as a percent of the screen (`verticalNavigatorHeight`, 65 by default). It slides in from that edge. On a 15" landscape screen, a vertical scrubber at the edge is within thumb reach. A bottom scrubber across 34 cm is not.
- **Bottom bar buttons are configurable** (`ReaderBottomButton`): WebView, Share, Reading mode, Crop borders, Rotation, Page layout, Shift double pages (only while double pages are on), and Settings (always shown).

## 5. Tap zones

Files: `ui/reader/viewer/navigation/*.kt`, `presentation/reader/ReaderNavigationOverlay.kt`. Regions are normalized rects `(left, top, right, bottom)`. Anything outside a region toggles the menu.

| Preset | PREV | NEXT |
| --- | --- | --- |
| L shaped (default) | `0,.33–.33,.66` and `0,0–1,.33` | `.66,.33–1,.66` and `0,.66–1,1` |
| Kindle-ish | `0,.33–.33,1` | `.33,.33–1,1` |
| Edge | `.33,.66–.66,1` | `0,0–.33,1` and `.66,0–1,1` |
| Right and left | `0,0–.33,1` | `.66,0–1,1` |
| Disabled | none | none |

Separate presets for paged and long strip (`navigationModePager`, `navigationModeWebtoon`). An invert mode swaps them horizontally, vertically, or both.
- The overlay paints each zone with its label in 64 sp white text with an 8 px black stroke and fades in and out. It shows for new users and, optionally, on every reader open.
- **Large screen issue:** a third of a 15" landscape screen is over 11 cm wide, and the L shape puts PREV across the whole top band. For 15"+, default to Right and left or Edge. Consider capping zone width in physical size (about 25% of the width) so the middle stays a large menu toggle.

## 6. Page layout options worth matching

From `ReaderPreferences.kt` and `PagerConfig`:
- Double pages, with a shift by one page (fixes off-by-one spreads), invert double pages, and a center margin type (none by default).
- Dual page split: splits a wide spread into two pages, with invert. A separate "rotate to fit" option exists for paged and long strip.
- Landscape zoom (on by default): zooms wide pages in landscape.
- Crop borders, kept separately for paged and long strip.
- Long strip side padding (Nano's centered column is similar). Option to disable zooming out in long strip.
- Double-tap zoom animation, 500 ms by default. Long strip double-tap zoom is a separate toggle.
- Smaller items: flash on page change (e-ink), keep screen on, fullscreen, show page number, show the reading mode name when a chapter opens.

## 7. What Nano already has vs. gaps

Already in `ui-rewrite` (from `touch-native`): paged and vertical modes, right-to-left, double page with pairing and a gap setting, a centered webtoon column, touch drag on the scrubber, pinch with a focal point, two-finger pan, double-tap zoom, swipe page turns, long-press context menus.

Gaps worth planning for, roughly in order of value on a 15" touchscreen:
1. Vertical edge scrubber, with left/right choice and a height percent.
2. Tap zone presets plus the first-run overlay, with large screen defaults.
3. Reader settings as a centered dialog about 460 px wide instead of a full-width sheet.
4. Two-pane series details (info pane up to 450 px).
5. A navigation rail with large targets, and an adaptive library grid with a minimum column width.
6. Shift double pages, center margin, splitting wide spreads.
7. A configurable reader bottom bar.

Visuals for all of this should follow `taste/oled-teal-reader` (pure black ground, `#5bd4ff` accent, `#004d61` selected containers).
