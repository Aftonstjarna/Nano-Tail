<p align="center"><img src="./.github/readme-images/logo.png" alt="Nano-Tail" width="128"></p>

<h1 align="center">Nano-Tail</h1>

<p align="center">
  <img src="https://img.shields.io/badge/macOS%20·%20Windows%20·%20Linux-desktop-e85a3c" alt="macOS · Windows · Linux">
  <a href="https://www.gpui.rs"><img src="https://img.shields.io/badge/Rust-GPUI-e85a3c" alt="Rust + GPUI"></a>
  <img src="https://img.shields.io/badge/Mihon-extensions-e85a3c" alt="Mihon extensions">
</p>

<p align="center">
  <a href="https://github.com/Aftonstjarna/Nano-Tail/releases"><img src="https://img.shields.io/badge/Releases-v0.4.0--beta.3-e85a3c" alt="Nano-Tail Releases"></a>
  <a href="https://discord.gg/BhgUAXHKzr"><img src="https://img.shields.io/badge/Upstream%20Nano%20Discord-join%20the%20server-e85a3c?logo=discord&logoColor=white" alt="Upstream Nano Discord"></a>
</p>

Nano-Tail is a fork of [NanoYomi](https://github.com/SELECT-stupidity-FROM-discord/NanoYomi) adapted for desktop 7&15" touchscreen devices, inspired by [Animetail](https://github.com/Animetailapp/Animetail). It runs the same extensions as [Mihon](https://github.com/mihonapp/mihon) and Tachiyomi in a native Rust + [GPUI](https://www.gpui.rs) UI backed by a small JVM extension host.

> **Branch layout:** `ui-rewrite` is the default branch for active Nano-Tail development. `main` stays synced cleanly as a mirror of upstream (`SELECT-stupidity-FROM-discord/NanoYomi`).

> **Note:** AI coding assistance was used during development of Nano-Tail.

![Library](./.github/readme-images/library.jpg)

| Reader | Reader — Color Filter |
| --- | --- |
| ![Reader](./.github/readme-images/reader.jpg) | ![Reader — Color Filter](./.github/readme-images/reader-settings-filter.jpg) |
| **Library Filters** | **Series Overview** |
| ![Library Filters](./.github/readme-images/library-filters.jpg) | ![Series Overview](./.github/readme-images/series.jpg) |
| **Edit Series Info** | **Sources** |
| ![Edit Series Info](./.github/readme-images/series-edit.jpg) | ![Sources](./.github/readme-images/sources.jpg) |
| **Source Settings** | **Appearance & Themes** |
| ![Source Settings](./.github/readme-images/source-settings.png) | ![Appearance & Themes](./.github/readme-images/settings-appearance.png) |

<details>
<summary>More screenshots (Reader, Settings & Sync)</summary>

| Reader Settings — Reading Mode | Reader Settings — Controls |
| --- | --- |
| ![Reader Settings — Reading Mode](./.github/readme-images/reader-settings-mode.jpg) | ![Reader Settings — Controls](./.github/readme-images/reader-settings-controls.jpg) |
| **Reader Settings — Display** | **Reader Save Menu (Double-Page)** |
| ![Reader Settings — Display](./.github/readme-images/reader-settings-display.jpg) | ![Reader Save Menu (Double-Page)](./.github/readme-images/reader-save-menu.png) |
| **Reading — Layout & Zoom** | **Reading — Scrubber, Tap Zones & Export** |
| --- | --- |
| ![Reading — Layout & Zoom](./.github/readme-images/settings-reading-layout.jpg) | ![Reading — Scrubber, Tap Zones & Export](./.github/readme-images/settings-reading-controls.jpg) |
| **Reading — Background, Auto-scroll & Wheel** | **Reading — Bottom Bar & Color Filters** |
| ![Reading — Background, Auto-scroll & Wheel](./.github/readme-images/settings-reading-display.jpg) | ![Reading — Bottom Bar & Color Filters](./.github/readme-images/settings-reading-filters.png) |
| **Library — Categories** | **Library — Updates & Background Service** |
| ![Library — Categories](./.github/readme-images/settings-library-categories.png) | ![Library — Updates & Background Service](./.github/readme-images/settings-library-updates.png) |
| **Sidebar Sync Button** | **Sync Status Toast** |
| ![Sidebar Sync Button](./.github/readme-images/sync-button.png) | ![Sync Status Toast](./.github/readme-images/sync-toast.png) |

</details>

## Features

* **Extensions & local reading:** Runs Mihon and Tachiyomi extensions from any repo you add (with signing-key verification and extension update-all / cookie clearing), plus a built-in local folder source (`<data>/local`) supporting ComicInfo and chapter archives.
* **Library & updates:** Category tabs or optional dial (with separate `All` and `Default` tabs plus custom tab ordering), configurable startup screen/category (`Open Nano-Tail on`), per-category sort options (`Unread chapters`, `Last read`, `Latest chapter`, `Most new`, `Title`, `Total chapters`, `Last update`, `Date added`, `Tracker score`, `Random`), seven tri-state filters (`Downloaded`, `Unread`, `Started`, `Bookmarked`, `Completed`, `Tracked`, `Suggestive / Ecchi`) with live filtered entry counts, category-scoped header counts and Continue Reading shelf, grouping (source, tag, status, tracker), optional Continue Reading shelf visibility and Library header source shortcuts, multi-select batch actions in both Library and chapter lists (including select-all per group and **Mark as unread** on chapters), pinned single-row chapter filter/search/download bar, blurred cover backdrop on series pages, click-to-expand cover preview with Save cover, manual series metadata/cover/link editing, right-click source-quality cover saving, and scheduled category-scoped library updates with manual refresh or optional headless background systemd service.
* **Reader:** Left-to-right, right-to-left (default), and vertical long-strip modes with per-series mode overrides (`Default`, `LTR`, `RTL`, `Vertical`), single/double page pairing, split wide spreads with invert order, border cropping, paged image scale modes (`Fit screen`, `Fit width`, `Fit height`, `Original`), zoom start position, webtoon side padding (`0%–25%`), reader background themes (`Theme`, `Black`, `Gray`, `White`, `Automatic`), custom brightness (`-75%` to `+100%`), RGBA color filters with six blend modes, grayscale, inverted colors, persistent page counter HUD with configurable placement, skip read/filtered/duplicate chapters, configurable auto-scroll, `Save` toolbar actions for left/right/combined pages (save to folder, export, set as cover), configurable bottom bar (position and width/height), and a 2–3 column landscape settings dialog synced with global Settings.
* **Touch & desktop input:** Native Wayland touchscreen tap, long-press, adjacent-page swipe transitions, chapter transition cards, pinch-to-zoom, two-finger pan gestures, middle-mouse drag-to-pan and unzoomed swipe page turns, smooth scroll-wheel/trackpad page turning with sensitivity and direction-invert controls, presets plus a freeform click-and-drag custom tap zone editor, and per-mode tap zone inversion.
* **Theming & UI density:** Nano-Tail branding and desktop icon set, 20 curated Material themes (each with light, dark, and optional pure black surfaces), a mix-and-match Custom theme builder seeded from the last selected theme with per-slot color wheel and hex input, Touch (48px target with larger circular icon controls), `7" Touch` (1.2× compact handheld layout), and Classic (compact) density modes plus UI scale controls, collapsible sidebar with a dedicated `Sources` page above `Downloads` and icon labels defaulting on non-Japanese locales, interactive vertical scrollbars across scrollable pages, tabbed Settings with row-level search, and custom Google Fonts selection.
* **Downloads, sources & tracking:** Dedicated `Sources` browser with per-source `Normal`/`Mixed`/`18+` content rating overrides (including split multi-instance sources such as Komga) and optional `Hide Komga prefix` display for custom Komga names, concurrent downloads (1–5 slots) with speed limiting, queue pause/resume/reordering, download ahead while reading, optional filename URL hash suffix, auto-delete after read with N-before offset and bookmarked/category exclusions, Mihon `.tachibk` backup and restore, [SyncYomi](https://github.com/syncyomi/syncyomi) v2 sync with data-type exclusions and live sync stage indicators, and MyAnimeList, AniList, Kitsu, MangaUpdates, and MangaBaka tracking with auto-update on read and track-on-add matching.

## New in Nano-Tail

Summary of features added in Nano-Tail beyond upstream NanoYomi. Items added recently are still labeled *(pending human testing)* until verified directly in the app.

### Appearance & Touch UI
* **Touch, 7" Touch & Classic density modes + UI scale:** Switch between `Touch` (48 px targets for 15"+ displays with larger circular icon controls), `7" Touch` (1.2× base scale, single-pane scrolling series overview, scrollable compact sidebar, and single-line search/filter bar), and `Classic` (compact desktop density), plus **UI scale** (`−`, percentage reset, and `+`) controls in `Settings → Appearance`.
* **20 Material themes + Custom theme builder:** Light, dark, system, and AMOLED Pure Black modes, horizontal desktop theme previews, and a mix-and-match Custom theme picker seeded from your last selected preset with color wheel and hex input for each slot.
* **Nano-Tail branding, sidebar & scrollbars:** Circular Nano-Tail emblem and branding across the sidebar, titlebar, app menus, and desktop/installer icons; dedicated `Sources` sidebar entry ordered above `Downloads`; default sidebar icons on non-Japanese locales (or switch back to kanji); outline-styled Incognito and clickable live-stage Sync buttons with floating sync toast; interactive vertical scrollbars across scrollable views; five categorized Settings tabs with row-level search; and persistent window size, position, and maximized state.

### Reader
* **Per-series reading mode & layout controls:** Override global reading mode (`Default`, `LTR`, `RTL` by default, `Vertical`) per title, pair double pages while splitting wide spreads (with invert order), crop white/black margins, pick paged image scaling (`Fit screen`, `Fit width`, `Fit height`, `Original`), adjust webtoon side padding (`0%–25%`), toggle webtoon double-tap zoom and zoom-out locks, landscape zoom and split-wide vertical strip options, automatic webtoon detection, page preload size (`1–16`), configurable auto-scroll interval and smooth mode, adjacent-page swipe transitions, chapter transition cards, and reader background (`Theme`, `Black`, `Gray`, `White`; *(pending human testing)* `Automatic` background matching).
* **Custom tap zones, bottom bar & input:** Native Wayland touchscreen tap, long-press, swipe, two-finger pinch-to-zoom, and pan gestures, middle-mouse button drag-to-pan (when zoomed or in Vertical mode) and swipe page turns (when unzoomed in Paged mode), smooth scroll-wheel/trackpad page turns in paged mode with sensitivity slider and invert direction toggle, freeform click-and-drag custom tap zone editing (for both paged and vertical modes) with inversion options, keyboard shortcut (`S`) to open the landscape 2–3 column reader dialog, configurable persistent page number position, and configurable bottom bar buttons; *(pending human testing)* bottom bar placement (`Bottom`, `Top`, `Left`, `Right` vertical bar) and width/height sliders.
* **Color filters, `Save` menu & utilities:** Dimming/tint overlays, persistent page counter HUD, skip read and duplicate chapters, `Save` toolbar menu offering Left page, Right page, and Combined spread choices in double-page mode to set as cover or save/export to `Downloads` (or a custom folder configured in `Settings → Reading → Export folder`); custom brightness (`-75` to `+100`), RGBA tint sliders with six blend modes, grayscale, inverted colors, image zoom start position (`Automatic`, `Left`, `Right`, `Center`), e-ink flash on page change (duration, interval, color), and long-tap page menu toggle.

### Library, Series Overview & Updates
* **Tabs, sorts, filters & grouping:** Separate built-in `All` and `Default` tabs alongside custom categories with local tab reordering, `Open Nano-Tail on` startup screen/category setting *(pending human testing)*, category-scoped header counts and `Continue reading` shelf, per-category sorting (including `Unread chapters` and undated-last ascending `Latest chapter` sort), seven tri-state filters (including `Suggestive / Ecchi`) with live filtered/search tab entry counts, grouping (`Source`, `Tag`, `Status`, `Tracker`, `Ungrouped`), sticky Library controls toolbar, floating jump-to-top button, multi-select batch actions including select-all per group, optional `Continue reading` bar visibility toggle, and optional quick source buttons in the Library header.
* **Series overview & manual editing:** Header Edit icon button opening an editor for cover (`Change cover` / `Reset cover`), status, title, author, artist, multi-line description, tags (`+ Add tag` / `Reset tags`), custom links, and `Reset info` while preserving overrides across source refreshes and keeping existing download folders matched to source titles; blurred faded **Cover backdrop** behind the header (with a toggle in `Settings → Appearance`); click-to-expand cover preview with **Save cover** button and right-click or long-press saving of overview covers at original source quality into the export folder; pinned single-row chapter search, filter, sort, and download bar above the chapter list; ellipsized chapter titles in the `Continue` button so long titles stay cleanly inside the pill; overview chapter `…` menu **Mark as unread**; and all chapter scanlators shown by default until filtered.
* **Scheduled updates & local folder source:** Built-in local folder source (`<data>/local`) loading ComicInfo, chapter archives, and cached covers directly on Library load, interval-based and category-scoped library updates, plus an optional headless background update and downloader systemd user service (`--write-service` / `--background-update`).
* **Library & Updates polish:** Four display modes (`Comfortable`, `Compact`, `Cover only`, `List`), configurable cover/row badges (`Unread`, `Downloaded`, `Local`, `Language`), inline library search bar, `Random` series picker, `Invert` library selection, smart update skip rules (`Unread`, `Unstarted`, `Completed`), sidebar Updates badge toggle, Unread-only Updates filter, and bulk selection actions on the Updates screen.

### Downloads
* **Queue & automation controls:** Pause/resume and reorder the download queue, run 1–5 concurrent download slots with a KiB/s speed cap, download upcoming chapters ahead while reading, append optional URL hash suffixes to chapter filenames, scope auto-downloads to unread chapters and specific categories, and delete the N chapters before a newly read chapter (respecting bookmarked/category exclusions).

### Sources, Privacy & Tracking
* **Tracker & sync refinements:** Exact-title tracker linking when adding a series, SyncYomi v2 sync fixes for category moves/reorders/deletions, incremental unread clearing across devices, bidirectional per-data-type sync exclusions (`Categories`, `Chapters`, `Tracking`, `History`), live sync status feedback, auto-update trackers on manual mark read (`Never`, `Ask`, `Always`), smart remote-refresh tracker merge before pushing, and a `Refresh` button inside the series Tracking drawer.
* **Dedicated Sources view, content ratings & privacy controls:** Separate `Sources` page with optional Library header shortcuts, direct per-source `Settings` buttons, and `MIXED` / `18+` badges; per-source `Normal`, `Mixed`, and `18+` rating overrides in extension settings supporting split multi-instance sources such as Komga (`Komga`, `Komga (2)`, `Komga (3)`); **Hide Komga prefix** option in Settings and Komga extension settings to display custom names alone; disable or enable individual sources, toggle extension repos on or off, Update All Extensions button, switch the tri-state content warning filter (`Safe`, `Mixed`, `18+`) with optional enforcement on installed extensions, enable app-wide or per-extension incognito mode (pauses reading history and progress writes), and inspect signing keys or revoke/restore trust per extension.

### Advanced, Troubleshooting & Maintenance
* **Network & Cloudflare tools:** Override the default User-Agent string, switch DNS-over-HTTPS between presets (`Off`, `Cloudflare`, `Google`, `Quad9`, `AdGuard`) or a custom URL with bootstrap IPs, toggle FlareSolverr/Byparr on or off, pick a solver timeout (`30s–120s`), test solver reachability, and clear extension cookies alongside webview browsing data.
* **Library maintenance & logs:** Refresh cover URLs across library series, batch-update library titles and metadata, reset per-series reading mode overrides back to default, toggle verbose HTTP debug logging, view redacted logs inside Settings, export full log dumps, and write crash reports (`crash.log`) on unexpected failures.

## Wayland Touch Backend

Nano-Tail builds against [`Aftonstjarna/gpui`](https://github.com/Aftonstjarna/gpui) (`wayland-touch` branch, rev `6fd6cb68`) instead of `Chelys-Bit-Perfect-Player/gpui` (`df270126`).

**What changed in the backend:**
- GPUI core (`crates/gpui/src/window.rs` and `crates/gpui/src/gestures.rs`) already had a touch gesture recognizer (`Window::dispatch_touch_event`) that turns raw touch points into taps, long presses, drags, scrolls, momentum, and pinch events.
- Upstream `gpui_linux`'s Wayland client (`crates/gpui_linux/src/linux/wayland/client.rs`) only bound `wl_pointer` and `wl_keyboard`. Because it never bound `wl_touch`, `PlatformInput::Touch` was never emitted on Wayland sessions and touchscreen input never reached app gesture handlers.
- Two GPUI commits on `Aftonstjarna/gpui` wire up the Wayland backend and multi-touch gestures:
  1. **`1dc9ce4b` (`gpui_linux: Wire Wayland wl_touch input into PlatformInput::Touch`):** Binds `seat.get_touch` when `wl_seat::Capability::Touch` is advertised (and releases it when lost), implements `Dispatch<wl_touch::WlTouch>` tracking each touch ID's surface and position, translates `Down`/`Motion`/`Up`/`Cancel` into `PlatformInput::Touch` (`TouchPhase::Started`/`Moved`/`Ended`/`Cancelled`), and cancels every active touch cleanly when `wl_touch::Event::Cancel` arrives (adapted from `zed-industries/zed#64079` with cancel delivery added).
  2. **`6fd6cb68` (`gpui: Recognize two-finger touchscreen pinch gestures`):** Adds a `Pinching` state to GPUI's gesture recognizer emitting `PinchEvent` with midpoint and multiplicative scale delta, ends an active single-finger pan when a second finger lands, and ignores a third finger.
- Systems without touchscreen capabilities on their Wayland seat remain unaffected, since `wl_touch` is bound only when `Capability::Touch` is advertised.

**Why this cannot be done in app code alone & upstream status:**
- On Wayland, a compositor only sends touchscreen events if the client binds `wl_touch` through `wl_seat::get_touch()`. GPUI already exposes `TouchDragEvent`, `PinchEvent`, `ScrollSource::Touch`, and `window.last_input_was_touch()`, so app-level touch handlers compile against upstream `Chelys` GPUI (`df270126`), yet remain unreachable at runtime on Wayland unless `gpui_linux` produces `PlatformInput::Touch`. GPUI's `TouchGestureRecognizer` also lacked a two-finger `Pinching` state for touchscreens.
- The GPUI patch is maintained on `Aftonstjarna/gpui:wayland-touch` and opened upstream at [SELECT-stupidity-FROM-discord/nano-gpui#1](https://github.com/SELECT-stupidity-FROM-discord/nano-gpui/pull/1).
- Because `nano-gpui#1` is still open for review, `SELECT-stupidity-FROM-discord/nano-gpui` remains at `df270126`, so `app/Cargo.toml` in Nano-Tail continues to pin `Aftonstjarna/gpui` at `6fd6cb68`. Once `nano-gpui#1` merges, `app/Cargo.toml` can switch directly to `SELECT-stupidity-FROM-discord/nano-gpui` with zero app code changes.

## Animetail Parity Audit

`0.x` releases track progress toward Animetail desktop feature parity, and `v1.0.0` marks reaching full desktop parity with Animetail. Items are only marked **Parity** (and versions bumped) after human testing confirms them.

Code-level comparison against Animetail (`04a2e84`), updated through `ui-rewrite` (`v0.4.0-beta.3`):

| Area | Status | What Nano-Tail has | Open gaps |
| --- | --- | --- | --- |
| **Library & Overview** | Parity core / Partial polish | Category tabs (`All` + `Default` + reorderable custom tabs), category-scoped header counts & Continue Reading shelf, per-category sort (`Unread chapters` + 9 others), 7 tri-state filters (`Downloaded`, `Unread`, `Started`, `Bookmarked`, `Completed`, `Tracked`, and `Suggestive / Ecchi`) with live filtered tab counts, grouping (source, tag, status, tracker), multi-select batch actions (+ `Invert` & group select-all), Continue Reading shelf (with hide toggle), optional header source buttons, `⌘K` search palette, 4 display modes (`Comfortable`, `Compact`, `Cover only`, `List`), configurable cover/row badges, inline search bar, `Random` pick button, chapter `Mark as unread`, pinned chapter filter/search/download bar, ellipsized `Continue` button label, blurred Cover backdrop, click-to-expand cover preview with Save cover & right-click source-quality cover saving, all scanlators shown by default, manual series overview editor (cover, status, title, author, artist, description, tags, custom links, reset) | Fixed/orientation grid column counts, per-tracker filter chips, secret categories |
| **Reader** | Parity core / Partial extras | Per-series reading mode override (`Default`/`LTR`/`RTL` default/`Vertical`), single/double + split wide spreads, adjacent-page swipe & chapter transition cards, paged image scale types (`Fit screen`/`Fit width`/`Fit height`/`Original`), webtoon side padding (`0%–25%`), border cropping, background themes (`Theme`/`Black`/`Gray`/`White`), webtoon double-tap/zoom-out locks, landscape zoom & split-wide vertical toggles, automatic webtoon detection, page preload (`1–16`), configurable auto-scroll, configurable page counter HUD position, skip read/filtered/duplicate chapters, dimming/tint filter, custom brightness (`-75..100`), RGBA filter with 6 blend modes, grayscale, inverted colors, image zoom start position, e-ink flash on page change, long-tap menu toggle, export page/spread to `Downloads` (configurable), freeform custom tap zones + inversion, middle-mouse drag-to-pan & swipe page turns, smooth scroll-wheel/touch page turns + sensitivity & invert toggles, set-as-cover & `Save` toolbar button with Left/Right/Combined spread choices; *(pending testing)*: `Automatic` background matching and bottom bar placement/size | — (copy/share replaced by folder export while `gpui_linux` clipboard is text-only) |
| **Appearance** | Partial | Light/Dark/System + AMOLED Pure black, 20 Material themes + mix-and-match Custom theme (last-preset seeding, color wheel + hex input), `Touch` / `7" Touch` / `Classic` density modes + larger Touch circular icon controls + UI scale (`−`/reset/`+`), Nano-Tail branding & circular iconset, collapsible sidebar (dedicated `Sources` entry above `Downloads`, icons default on non-Japanese locales or kanji), interactive vertical scrollbars, 3 Google Font slots; *(pending testing)*: `Open Nano-Tail on` start screen choice | Cover-based palette generation, app translation/language picker, date/time format options, images in descriptions |
| **Downloads** | Parity | Folder or `.cbz` Mihon layout, queue pause/resume/reorder, 1–5 concurrent slots, KiB/s speed limit, download ahead while reading, optional URL hash suffix, auto-download (unread-only + category include/exclude), auto-delete after read (N-before offset + bookmarked/category exclusions) | Per-cache storage usage breakdown |
| **Sources & Extensions** | Parity core / Partial flags | Dedicated `Sources` page, repo add/remove, repo enable/disable, signing-key checks + revocable trust, install/update/update-all/remove, `.jar` file install, per-extension settings & language toggles, per-source disable/enable, per-source `Normal`/`Mixed`/`18+` content rating overrides including split Komga instances, optional `Hide Komga prefix` display, app-wide & per-extension incognito mode, tri-state content filter (`Safe`/`Mixed`/`18+`), clear cookies, global search, open series/chapters in browser, migration, webview Cloudflare/login, local folder source (direct cover caching) | — |
| **Tracking** | Partial | MyAnimeList, AniList, Kitsu, MangaUpdates, MangaBaka; OAuth/browser & token login; auto-update on read & manual mark read (`Never`/`Ask`/`Always`); exact-title track on add; smart remote-refresh tracker sync; Tracking drawer `Refresh` button | Enhanced source-provided tracker IDs, remaining anime/niche services |
| **Updates** | Partial | Scheduled interval (`never`, launch, `12h`/`24h`/`48h`/`72h`, weekly), optional headless background systemd service/timer (`--write-service` / `--background-update`), category include/exclude scoping, smart skip rules (unread/unstarted/completed), manual Refresh library, day-grouped Updates screen, sidebar badge toggle, Unread-only filter, Updates multi-select (`All`/`Invert`/`None`, mark read/unread, bookmark, download, delete downloads) | Group update mode, custom release-period interval skipping |
| **Advanced** | Partial | Clear cover/page caches, custom FlareSolverr/Byparr solver URL/enable/timeout/test, DNS-over-HTTPS presets + custom URL/bootstrap, custom User-Agent override, JVM heap limit, local/portable data storage, SyncYomi v2 sync + data-type exclusions + live status toast, in-app log viewer/export & crash reports, refresh covers / update titles / reset reading modes | App lock |

Desktop-only skips compared to Android (no equivalent needed on Linux/macOS/Windows): Wi-Fi/charging/unmetered restrictions, Android cutout & status bar, Shizuku installer, external Android downloaders, volume key paging, battery optimization prompts.

## Download

Pre-built installers and portable archives for macOS, Windows, and Linux (`x64` and `ARM64`) are published on the [Nano-Tail Releases](https://github.com/Aftonstjarna/Nano-Tail/releases) page:

- **Latest pre-release:** [`v0.4.0-beta.3`](https://github.com/Aftonstjarna/Nano-Tail/releases/tag/v0.4.0-beta.3)
- **Previous pre-release:** [`v0.4.0-beta.2`](https://github.com/Aftonstjarna/Nano-Tail/releases/tag/v0.4.0-beta.2)

Each package bundles the extension host and a trimmed Java runtime, so you don't need to install Java separately.

| Platform | File |
|-------|-------|
| macOS | `.dmg` (drag Nano-Tail to Applications) |
| Windows | `.msi` (installs for your user without admin rights, with a Start menu entry and a desktop shortcut) |
| Linux | `.flatpak` (open with your software center such as Discover or GNOME Software, or see **Advanced Install** below) |
| Ubuntu 24.04+, Debian 13+ | `.deb` (open with your software center, or see **Advanced Install** below) |

The macOS app isn't signed yet. The first time, right-click it and choose Open, or run `xattr -cr /Applications/Nano.app`.

### Portable

Each platform also has a portable download (`nano-<platform>-portable.zip`, or `.tar.gz` on Linux). Unpack it anywhere, such as a USB drive. Your library, settings, extensions and downloads are kept in a `data` folder inside it, so the whole folder can be moved. To update, move your `data` folder into the new copy.

* The `data` folder holds your sync key and tracker sign-ins, so look after the drive.
* A download only runs on the platform it was built for. The `data` folder can be moved between them.
* On macOS, run `xattr -cr` on the unpacked folder before the first launch. macOS keeps the built-in browser's site data on the computer, so you may need to pass site checks again on another Mac.
* On Linux, the portable build uses the system's WebKitGTK 4.1 and GTK 3, and needs a distribution as new as Ubuntu 24.04. The drive must allow running programs.
* On Windows it needs the WebView2 runtime, which Windows 10 and 11 normally include.

## Issues, Feature Requests and Contributing

Bugs and feature requests specific to Nano-Tail can be filed in [GitHub Issues](https://github.com/Aftonstjarna/Nano-Tail/issues). General questions about upstream NanoYomi can go in the [upstream Nano Discord](https://discord.gg/BhgUAXHKzr) (that server is for upstream Nano, not Nano-Tail).

## Disclaimer

Nano-Tail isn't affiliated with Mihon, Tachiyomi, Animetail, or any extension repo. It doesn't host any content; extensions fetch it from third-party sites.

## Credits

* Forked from [NanoYomi](https://github.com/SELECT-stupidity-FROM-discord/NanoYomi) by `SELECT-stupidity-FROM-discord`.
* UI direction, **Tidal Wave** / **Default** palettes, and feature inspiration from [Animetail](https://github.com/Animetailapp/Animetail) and [Mihon](https://github.com/mihonapp/mihon) (Apache-2.0).
* Wayland `wl_touch` GPUI wiring adapted from `zed-industries/zed#64079` on top of [Chelys GPUI](https://github.com/Chelys-Bit-Perfect-Player/gpui).

## License

Nano-Tail (NanoYomi) is licensed under the [Mozilla Public License 2.0](./LICENSE).

## Advanced Install

### Linux Flatpak CLI

```sh
flatpak install nano-linux-x64.flatpak
```

Replace `x64` with `arm64` on ARM64 systems.

### Linux DEB CLI

```sh
sudo apt install ./nano-linux-x64.deb
```

Replace `x64` with `arm64` on ARM64 systems. The `.deb` does not update itself, so download the new file when Nano-Tail reports an update. It shares its library with the Flatpak; if you previously installed the Flatpak, remove it first with `flatpak uninstall io.github.aftonstjarna.NanoTail` so an older copy does not open the same library. Your library stays intact.

### Building from Source

Nano-Tail needs Rust (2024 edition) and JDK 17 or newer.

```sh
# The extension host
cd host && ./gradlew installDist

# The app (finds the host build next to it)
cd ../app && cargo run --release
```

Environment variables:
* `NANO_HOST`: path to the extension host launcher, if it isn't the dev build in `host/`.
* `NANO_DATA`: directory where Nano-Tail stores its library, extensions, and caches.

A build with a `portable.txt` file beside the binary (in `Contents/Resources` for a macOS app) stores them in a `data` folder instead.
