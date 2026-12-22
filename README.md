<p align="center"><img src="./.github/readme-images/logo.png" alt="Nano" width="128"></p>

<h1 align="center">Nano</h1>

<p align="center">
  <img src="https://img.shields.io/badge/macOS%20·%20Windows%20·%20Linux-desktop-e85a3c" alt="macOS · Windows · Linux">
  <a href="https://www.gpui.rs"><img src="https://img.shields.io/badge/Rust-GPUI-e85a3c" alt="Rust + GPUI"></a>
  <img src="https://img.shields.io/badge/Mihon-extensions-e85a3c" alt="Mihon extensions">
</p>

<p align="center">
  <a href="https://discord.gg/BhgUAXHKzr"><img src="https://img.shields.io/badge/Discord-join%20the%20server-e85a3c?logo=discord&logoColor=white" alt="Discord"></a>
</p>

Nano is a free and open source manga reader for the desktop. It runs the same extensions as [Mihon](https://github.com/mihonapp/mihon) and Tachiyomi, so the sources you use on your phone work on your computer too. The app is native (Rust and [GPUI](https://www.gpui.rs), the UI framework behind Zed), and extensions run in a small JVM host beside it.

![Library](./.github/readme-images/library.jpg)

| Browse | Series |
|-------|-------|
| ![Browse](./.github/readme-images/browse.jpg) | ![Series](./.github/readme-images/series.jpg) |
| **Reader** | **History** |
| ![Reader](./.github/readme-images/reader.jpg) | ![History](./.github/readme-images/history.jpg) |
| **Extensions** | **Settings** |
| ![Extensions](./.github/readme-images/extensions.jpg) | ![Settings](./.github/readme-images/settings.jpg) |

![Downloaded](./.github/readme-images/downloaded.jpg)

## Features

* Runs Mihon and Tachiyomi extensions from any repo you add. Nano ships no repo, and only runs a repo's extensions if they're signed with the key it saved when you added it. You can also install a jar from your computer at your own risk.
* A library with unread counts, the latest chapters and your history.
* Left to right, right to left and vertical reading, one page or two side by side, with a page scrubber and chapter list.
* Chapter downloads for reading offline, as image folders or CBZ.
* Per-series scanlator filters and migration to another source.
* Cloudflare checks passed in a built-in web engine.
* Mihon `.tachibk` backup and restore, [SyncYomi](https://github.com/syncyomi/syncyomi) sync, and MyAnimeList, AniList, Kitsu, MangaUpdates and MangaBaka tracking.
* Bounded memory use, and a bundled Java runtime so there is nothing else to install.

## Download

Get Nano for macOS, Windows and Linux (x64 and ARM64) from the [latest release](https://github.com/SELECT-stupidity-FROM-discord/NanoYomi/releases/latest). Each one includes the extension host and a small Java runtime, so you don't need to install Java.

| Platform | File |
|-------|-------|
| macOS | `.dmg` (drag Nano to Applications) |
| Windows | `.msi` (installs for your user without admin rights, with a Start menu entry and a desktop shortcut) |
| Linux | `.flatpak` (`flatpak install nano-linux-x64.flatpak`, or `arm64`) |
| Ubuntu 24.04+, Debian 13+ | `.deb` (`sudo apt install ./nano-linux-x64.deb`, or `arm64`) |

The macOS app isn't signed yet. The first time, right-click it and choose Open, or run `xattr -cr /Applications/Nano.app`.

### Flatpak on Linux

Nano is also on [FlatPark](https://flatpark.org/apps/app.nano.Reader/), a community Flatpak repository. Add the repository once, then install:

```sh
flatpak --user remote-add --if-not-exists flatpark https://dl.flatpark.org/flatpark.flatpakrepo
flatpak --user install flatpark app.nano.Reader
```

Or download the [`.flatpakref`](https://dl.flatpark.org/app.nano.Reader.flatpakref) and open it with your software installer.

Thank you to the FlatPark team for listing Nano.

### DEB on Ubuntu and Debian

The `.deb` doesn't update itself, so download the new one when Nano says there's an update. It shares its library with the Flatpak. If you have the Flatpak, remove it first with `flatpak uninstall app.nano.Reader`, since an older one can replace a library it can't read. Your library stays.

### Portable

Each platform also has a portable download (`nano-<platform>-portable.zip`, or `.tar.gz` on Linux). Unpack it anywhere, such as a USB drive. Your library, settings, extensions and downloads stay in a `data` folder inside it, so the whole folder can be moved. To update, move your `data` folder into the new copy.

* The `data` folder holds your sync key and tracker sign-ins, so look after the drive.
* A download only runs on the platform it was built for. The `data` folder can be moved between them.
* On macOS, run `xattr -cr` on the unpacked folder before the first launch. macOS keeps the built-in browser's site data on the computer, so you may need to pass site checks again on another Mac.
* On Linux, the portable build uses the system's WebKitGTK 4.1 and GTK 3, and needs a distribution as new as Ubuntu 24.04. The drive must allow running programs.
* On Windows it needs the WebView2 runtime, which Windows 10 and 11 normally include.

## Building

Nano needs Rust (2024 edition) and JDK 17 or newer, plus [NASM](https://www.nasm.us) on an x86-64 machine. Linux also needs the packages in the "Linux packages" step of `.github/workflows/build.yml`.

```sh
# The extension host
cd host && ./gradlew installDist

# The app (finds the host build next to it)
cd ../app && cargo run --release
```

Environment variables:
* `NANO_HOST`: path to the extension host launcher, if it isn't the dev build in `host/`.
* `NANO_DATA`: where Nano keeps its library, extensions and caches.

A build with a `portable.txt` file beside the binary (in `Contents/Resources` for a macOS app) keeps them in a `data` folder instead.

The built-in web engine (WebKit on macOS, WebView2 on Windows, WebKitGTK on Linux) handles Cloudflare checks and extensions that use a hidden WebView. On Linux, sign-ins and checks without a checkbox open in their own window.

## Issues, Feature Requests and Contributing

Questions and quick bug reports are welcome on [Discord](https://discord.gg/BhgUAXHKzr). Anything that needs tracking belongs in a GitHub issue. To work on Nano itself, start with the [contributing guide](./CONTRIBUTING.md).

<details><summary>Issues</summary>

Check the open issues before filing a new one. One issue per problem, please.

</details>

<details><summary>Bugs</summary>

Include your OS, the extension and series involved, and the steps that reproduce it. Logs from a terminal run (`cargo run`) help a lot.

</details>

<details><summary>Feature Requests</summary>

Describe what you want to do and why. Source requests belong in the extension repo that hosts the source, not here.

</details>

## Disclaimer

Nano isn't affiliated with Mihon, Tachiyomi or any extension repo. It doesn't host any content; extensions fetch it from third-party sites.

## License

NanoYomi is licensed under the [Mozilla Public License 2.0](./LICENSE).
