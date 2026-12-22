# Contributing to Nano

Thanks for wanting to help. Bug reports, fixes, features and testing on your platform are all welcome.

Please read the [Code of Conduct](./CODE_OF_CONDUCT.md) before taking part.

## Questions and bug reports

Quick questions and rough bug reports are welcome on [Discord](https://discord.gg/BhgUAXHKzr). Anything that needs tracking belongs in a GitHub issue, using the bug or feature template.

* Search the open issues first, and keep to one problem per issue.
* For a bug, give your OS and version, Nano's version or commit, the extension and series involved, and the steps that reproduce it. Logs from a terminal run (`cargo run`) help a lot.
* Requests for a new source go to the extension repo that hosts it, not here. Nano only runs extensions.

## Getting set up

You need Rust (2024 edition) and JDK 17 or newer. On an x86-64 machine you also need [NASM](https://www.nasm.us), which builds the AVIF decoder.

```sh
# The extension host
cd host && ./gradlew installDist

# The app, which finds the host build next to it
cd ../app && cargo run
```

Point `NANO_DATA` at a scratch folder while you work, so your real library stays untouched:

```sh
NANO_DATA=/tmp/nano-dev cargo run
```

On Linux, install the packages GPUI and the web engine need first. The list is in the "Linux packages" step of `.github/workflows/build.yml`.

## How the code is laid out

* `app/` is the desktop app, in Rust with [GPUI](https://www.gpui.rs). Each screen has its own file (`library.rs`, `manga.rs`, `reader.rs`, `settings.rs` and so on). `store.rs` holds the library and settings, `store/db.rs` saves them to SQLite, and `sync.rs` handles SyncYomi and backups.
* `host/` is the extension host, a small JVM program. It loads Mihon and Tachiyomi extension jars and talks to the app over stdin and stdout. It includes stand-ins for the Android classes extensions expect (`host/src/main/java/android/...`).
* `packaging/` has the icons and what's needed for the Windows installer, the Flatpak and the portable builds.

## Making a change

1. Fork the repo and create a branch from `main` with a short descriptive name, such as `fix/reader-scroll-jump` or `feat/kitsu-tracking`.
2. Keep each pull request to one change. A small PR gets reviewed much faster than a big one.
3. For anything large, such as a new screen, a storage change or a new dependency, open an issue or ping me on [Discord](https://discord.gg/BhgUAXHKzr) first so we can agree on the approach.
4. Open the pull request against `main`. Say what it changes, why, and how you tested it. Add a screenshot or short clip for anything visual.

Don't push to `main` directly. Everything goes through a pull request.

### Before you open the pull request

```sh
cd app && cargo test && cargo clippy
cd ../host && ./gradlew test
```

* Tests pass, and `cargo clippy` adds no new warnings.
* You tried the change in the running app, on your platform.
* Nano runs on macOS, Windows and Linux. Avoid platform-only code unless it sits behind `cfg` with a fallback for the others. Say in the PR which platforms you tested on.

## Things to keep in mind

* **Mihon compatibility.** Backups, sync and tracking use Mihon's formats, ids and numbers, so a phone and Nano can share a library. Don't change those formats.
* **Existing users' data.** People's libraries are in `library.db`, and a change to how it's stored must still open the old file. Someone updating from an early version may still have a `library.json`, so keep the code that imports it.
* **New fields.** The library is saved in typed tables, so a field added to `Series`, `Data` or anything inside them also needs a column or table in `app/src/store/db.rs`, or it is lost on restart. `every_field_survives_a_round_trip` stops compiling when a field is added and fails until it is saved, so give the new field a value there. A new column also needs an upgrade step in `MIGRATIONS` (a new table doesn't), because people already have the old tables and the app won't open their file without it. `a_layout_2_database_still_loads` opens a real old file and fails until the step is written. Don't rewrite an old step once it has shipped.
* **Memory.** Nano keeps memory use bounded, and the extension host runs with a small heap. Be careful with caches that can grow without limit.
* **Dependencies.** Prefer the standard library or a dependency already in use. A new crate or Gradle dependency needs a reason in the PR.
* **Extensions.** An extension from a repo only loads if it's signed with that repo's key. A jar someone picks from their own computer can be installed after a warning. Don't weaken either one.

## Style

* Match the style of the code around your change. Don't run `cargo fmt` over whole files: the code isn't formatted with it, and the reformatting would bury your change.
* Comments are short, plain sentences on one line, and explain why the code does something, not what it does.
* Write commit messages the way you'd say them out loud, for example "Fix pages jumping back when the window resizes". Skip prefixes like `fix:` or `feat:`.
* Keep user-facing text short and plain.

## Releases

Maintainers make releases by running the Build workflow by hand on `main`. It builds Nano for every platform, then tags the version in `app/Cargo.toml` and publishes the release. Merging to `main` alone doesn't publish anything.

## License

By contributing, you agree that your contributions are licensed under the [Mozilla Public License 2.0](./LICENSE), like the rest of Nano.
