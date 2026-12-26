# tag-tune

English | [简体中文](README.zh-CN.md)

A [GPUI](https://gpui.rs) + [GPUI Kit](https://gpui-kit.com) desktop application for editing audio
file metadata: title, artist, album, album artist, genre, year, track/disc numbers, comment and
embedded cover art.

## Screenshots

| Start screen | Main editor | Settings |
| --- | --- | --- |
| ![Start screen](screenshots/start.png) | ![Main editor](screenshots/editor.png) | ![Settings](screenshots/settings.png) |

## Features

- **Reads and writes tags** for MP3, FLAC, OGG Vorbis, Opus, M4A/MP4, WAV, AIFF, APE, WavPack,
  Musepack, AAC and DSF through [`lofty`](https://crates.io/crates/lofty).
- **Cover art**: preview the embedded cover, pick a new PNG/JPEG/GIF/BMP image, or remove it.
- **Tag-format aware**: ID3v2 for MP3/WAV/AIFF, Vorbis comments for FLAC/OGG/Opus, MP4 `ilst` for
  M4A. Existing items the editor does not manage (composer, ISRC, replay gain, …) are preserved,
  and the audio stream is never re-encoded.
- **Drag and drop** an audio file onto the window, or use the native file dialog (`Open audio
  file…`).
- **MusicBrainz auto-fill**: *Search MusicBrainz* uses the form's Title and Artist (read from the
  file's tags, or typed in manually when the file has none), queries
  `https://musicbrainz.org/ws/2/recording?query=recording:"<title>" AND artist:"<artist>"&fmt=json&limit=10&offset=<offset>`
  with a `User-Agent` header. Search is paged on the service: the response's `count` is the overall
  number of matching recordings, `limit` is the page size (10) and `offset` is the zero-based
  recording offset. Each recording on the current page contributes one candidate using its
  best-ranked release (official studio albums first, singles/compilations/live releases later);
  the first page requires a relevance score of at least 60. After you choose a candidate, it fills
  title, artist, album, album artist, release date, track/disc numbers and genre and downloads that
  release's 1200 px front cover from the Cover Art Archive
  (`https://coverartarchive.org/release/<release-mbid>/front-1200`, which resolves to the
  `..._thumb1200.jpg` image). The lookup runs off the UI thread, retries briefly on HTTP 429/503,
  and keeps your Comment and any fields the match lacks. MusicBrainz candidates are not localized
  by artist aliases; Simplified/Traditional Chinese conversion follows the interface language
  (see *Candidate picker* and *Settings* below).
- **Switchable metadata source** — the lookup bar has a **MusicBrainz / NetEase** switch:
  - **NetEase Cloud Music**: queries the Open Platform song-search API
    (`https://openapi.music.163.com/openapi/music/basic/search/song/get/v3`) with
    `keyword = "<Title>"` (song title only; the Artist field is optional), `limit = 10`, `offset = page * 10`. The endpoint's overall total (`data.recordCount`, with `total` / `songCount` fallbacks) drives server-side pagination, and later pages request their own `offset`. Requests follow the official CLI
    model: `appId`, `signType=RSA_SHA256`, millisecond `timestamp`, `device`, `bizContent` and an
    `accessToken`; the parameters (except `sign`) are sorted by key and joined as raw
    `key=value&…` values, signed with **RSA PKCS#1 v1.5 + SHA-256** using your PrivateKey and sent
    as a base64 `sign`. Search results appear in the candidate dialog ten at a time, with
    *Previous* / *Next* (or the page-jump box) fetching pages from the service and the overall
    result count shown at the bottom. After you choose one, it fills Title, Artist, Album, Album artist, Year, Track, Disc,
    Genre and cover art when the returned metadata provides them; the album cover is downloaded
    from NetEase's image CDN (and, when the chosen hit has no cover, looked up via
    `song/detail/get/v2`). Your Comment and fields the result lacks are kept.
  - **NetEase sign-in**: the search endpoint requires a user-authorized token (the anonymous token
    only allows the login endpoints and makes search answer `301 用户未授权当前接口`). Press
    *Scan to sign in* in the lookup bar or Settings, scan the QR code with the NetEase Cloud Music
    mobile app and confirm. The app renders the QR code itself, polls until confirmed/expired, and
    stores the user token (about 24 hours) together with a persistent `ncmcli_…` device ID in
    `netease-session.json` in the config directory. When the session expires, searching opens the
    sign-in dialog again. *Sign out* clears the stored token.
  - **Credentials from `.env` / environment / `settings.json`.** The AppID and PrivateKey are not
    embedded in the source or binary. By default they are read from a local, git-ignored `.env`
    file using the keys `TAG_TUNE_NETEASE_APP_ID` and `TAG_TUNE_NETEASE_PRIVATE_KEY` (see
    `.env.example`). Users can override each value with the real environment variables or with
    `app_id` and `private_key` in `settings.json` (raw base64 PKCS#8 DER or PEM text). Precedence
    is **environment variable → `settings.json` → `.env`**; empty values are ignored. `.env` is
    searched in the config directory, the current working directory (the repository root when
    running `cargo run`), then the executable's directory. The Settings dialog only shows the
    NetEase account status and sign-in actions, not the credentials.
  - API errors, expired QR codes and network failures are reported in the status bar / sign-in
    dialog in English or Chinese.
- **Candidate picker**: every successful search opens a modal listing the returned candidates
  (album-cover thumbnail on the left, plus title, artist, album, year and track number) without
  changing the form. Thumbnails load lazily in the background at 500×500 (Cover Art Archive
  `front-500` for MusicBrainz, `param=500y500` for NetEase); candidates without a cover URL show a
  placeholder. Selecting a candidate downloads the full 1200 px cover instead (`front-1200` /
  `param=1200y1200`).
  Both sources page on the server: the list shows up to **10 candidates per page**, and clicking
  *Previous* / *Next* or entering a 1-based page number in the **Go to page** box (Enter or *Go*,
  clamped to the available pages) requests that page with the source's `offset` and page size 10.
  The page indicator and overall total count are shown at the bottom; the list area has a fixed
  maximum height and a vertical scrollbar when 10 rows do not fit. Choosing a candidate fetches
  only that candidate's full cover art / details in the background and then fills the form;
  *Cancel*, the close button or clicking the backdrop closes the dialog and leaves the current
  fields untouched. The dialog follows the size, language, appearance and color-theme settings.

  Candidate metadata from both MusicBrainz and NetEase is converted with **OpenCC** (`s2t` / `t2s`)
  according to the interface language: 简体中文 converts Chinese text to Simplified, 繁體中文
  converts it to Traditional, and English leaves metadata as returned by the source. The same
  conversion is applied to the text filled into the form (title, artist, album, album artist and
  genre; year, track/disc numbers, cover art and your existing comment are not converted). Latin
  text such as English titles and artist names passes through OpenCC unchanged.
- **Save / Revert** with dirty tracking: empty fields are removed from the tag, `Track`/`Disc`
  accept `3` or `3/12`, and files are only rewritten when you press *Save changes* (or press Enter
  in a field).
- **Custom window title bar** (`gpui_kit::component::TitleBar`): the native title bar is replaced
  by a slim integrated bar with the app logo, subtitle, a **Settings** button, drag-to-move,
  double-click maximize and the native minimize / maximize-restore / close controls (with Windows
  Snap Layouts hit-testing). The window is created through `TitleBar::window_options()`.
- **Settings dialog** (gear button in the title bar):
  - **Interface size** — Small / Medium / Large scales typography, rem-based spacing, control
    heights and explicit card/cover/sidebar dimensions. **Medium is the default** for new installs.
  - **Language** — Follow system / English / 简体中文 / 繁體中文. The default is *Follow system*:
    Simplified Chinese when the OS locale is `zh`, `zh-CN`, `zh-SG` or another Simplified Chinese
    tag, Traditional Chinese for `zh-TW`, `zh-HK`, `zh-MO` and `zh-Hant` locales, and English
    otherwise. Switching language updates labels, placeholders, buttons, hints and status messages
    immediately (Traditional Chinese interface text is converted with OpenCC from the Simplified
    Chinese text bundle). The language also chooses the OpenCC script used to convert metadata from
    both lookup sources: 简体中文 → Simplified, 繁體中文 → Traditional, English → no conversion;
    *Follow system* uses the locale resolution above.
  - **Appearance** — Follow system / Dark / Light, defaulting to *Follow system*: follows the OS
    light/dark appearance and repaints when the system appearance changes. The Default color theme
    uses Tag Tune's explicit palette for contrast via the GPUI Kit theme system: light mode uses
    soft `#f5f5f5` cards on white with white buttons that hover to `#e4e4e7`; dark mode keeps
    `#262626` cards with `#2e2e33` buttons that hover to `#3f3f46` (and brighter hover steps for
    primary buttons). Form inputs are taller (42 × the interface scale) with 10 px × the interface
    scale of vertical padding, and input focus borders/rings follow the active theme's primary
    color.
  - **Color theme** — **Default**, **Ayu**, **Catppuccin**, **Everforest**, **Flexoki**,
    **Gruvbox**, **Solarized**. The six named families are official gpui-component theme files
    (v1.1.0, bundled under `assets/themes/`) and automatically switch to their light or dark variant
    according to the Appearance setting (for example Catppuccin Latte / Mocha, Gruvbox Light / Dark).
    The dialog keeps its header and *Done* button fixed while the settings sections scroll.
  - **NetEase Cloud Music** — account status with *Scan to sign in* / *Sign in again* / *Sign out*.
    AppID and PrivateKey are loaded from the environment, `settings.json`, or a local `.env` file
    and are not shown in the dialog.
  - Changes apply live and are saved to `settings.json` in the user config directory:
    `%APPDATA%\tag-tune\` on Windows, `~/Library/Application Support/tag-tune/` on macOS,
    `~/.config/tag-tune/` on Linux. Set `TAG_TUNE_CONFIG_DIR` to use another directory. The NetEase
    token/device state is kept separately in `netease-session.json` in the same directory.

## Run

```sh
cargo run                          # start with the empty editor
cargo run -- path/to/track.flac    # open an audio file on startup
cargo run -- --demo                # editor populated with sample metadata and cover
```

The first build compiles GPUI and its dependencies and takes a few minutes.

### Windows installer

The Windows x64 installer is built with [Inno Setup 6](https://jrsoftware.org/isinfo.php):

```sh
cargo build --release
iscc installer\tag-tune.iss
```

The installer is written to `dist\tag-tune-0.1.0-x64-setup.exe`. Its wizard offers **Install for me
only** (the default, no administrator rights) or **Install for all users** (requires administrator
approval), always shows the destination page so the installation directory can be changed, creates
a Start Menu shortcut and uninstaller, offers an unchecked desktop-shortcut task, and an optional
launch-after-install checkbox. English, Simplified Chinese and Traditional Chinese wizard
languages are included. `tag-tune.exe` embeds the Tag Tune logo and version resources from
`assets/TagTune.ico` through `build.rs` / `winresource`; the installer uses the same icon.

### NetEase credentials (`.env`)

To use the NetEase metadata source, create a `.env` file next to `Cargo.toml` (for `cargo run`) or
in the app config directory (`%APPDATA%\tag-tune\.env` on Windows) and fill in:

```dotenv
TAG_TUNE_NETEASE_APP_ID=your-app-id
TAG_TUNE_NETEASE_PRIVATE_KEY=your-private-key
```

`.env.example` is the tracked template; `.env` and `.env.*` are ignored by git. For a packaged
build, place `.env` in the config directory or next to the executable, or set the environment
variables / `app_id` + `private_key` in `settings.json`. Precedence for each value is process
environment variable → `settings.json` → `.env`.

## Verify

```sh
cargo test
# Optional live smoke tests (need network access to MusicBrainz + Cover Art Archive):
cargo test musicbrainz::tests::live_musicbrainz_lookup_smoke -- --ignored --nocapture
cargo test musicbrainz::tests::live_musicbrainz_paged_search_smoke -- --ignored --nocapture

# Optional live NetEase tests (pass credentials via the environment; they override .env/settings):
$env:TAG_TUNE_NETEASE_APP_ID = "..."; $env:TAG_TUNE_NETEASE_PRIVATE_KEY = "..."
cargo test netease::tests::live_qr_login_smoke -- --ignored --nocapture
# Search also needs a user token from a QR sign-in (or from a completed in-app login):
$env:TAG_TUNE_NETEASE_ACCESS_TOKEN = "..."; $env:TAG_TUNE_NETEASE_DEVICE_ID = "ncmcli_..."  # device ID optional
cargo test netease::tests::live_search_smoke -- --ignored --nocapture
```

The test suite covers tag round-trips across MP3/FLAC/OGG/Opus/M4A/WAV, MusicBrainz query building,
JSON parsing, one-candidate-per-recording release ranking, `limit=10` / `offset` / `count` paging,
cover download and `User-Agent` headers (with a local mock HTTP server), NetEase request signing
(verified against a throwaway test key), signed search/QR-login flows against a local mock server,
search-result parsing, release-date conversion, session persistence and validity, settings
persistence (including `zh-hant` and locale resolution for Simplified/Traditional regions),
English/Simplified/Traditional Chinese strings, OpenCC metadata conversion (including Latin text
left untouched), system-locale and system-appearance resolution, `.env` parsing and credential
precedence (environment → settings → `.env`), candidate search/selection, MusicBrainz and NetEase
`limit=10` / `offset` paging and picker thumbnails (500×500 thumbnails, with only the chosen cover
downloaded at 1200 px), plus headless GPUI UI tests that open files, apply lookups, exercise the
candidate popup (render, select/cancel, cover fill, 10-per-page rows, scrollable list, page-jump
parsing and controls, totals), save metadata to disk, switch metadata sources, render the QR
sign-in overlay, and drive the settings dialog (size, language including 繁體中文, appearance,
color themes including theme-primary focus rings, the *Follow system* options and default size).
The live NetEase tests are `#[ignore]`d
and only run when explicitly requested; they read credentials from the environment. Local `.env`
files are git-ignored and no credentials are embedded in the source or binary.

## License

Licensed under the [MIT License](LICENSE). Copyright (c) 2026 Zhu Bei.

## Layout

| Path | Purpose |
| --- | --- |
| `README.md`, `README.zh-CN.md` | English and Simplified Chinese documentation |
| `LICENSE` | MIT License |
| `screenshots/` | Screenshots shown in this README (start screen, editor, settings) |
| `build.rs` | Embeds the application icon and version resources into `tag-tune.exe` on Windows (via `winresource`) |
| `installer/tag-tune.iss` | Inno Setup 6 installer script (install mode choice, editable destination, shortcuts, uninstaller, optional launch) |
| `installer/Chinese*.isl` | Simplified and Traditional Chinese Inno Setup wizard translations |
| `dist/` | Built installer output (`tag-tune-0.1.0-x64-setup.exe`, generated by Inno Setup) |
| `src/main.rs` | GPUI application entry point: loads settings, applies theme, opens the window with `TitleBar::window_options()` |
| `src/app.rs` | `TagTuneApp` view/state built with GPUI + GPUI Kit components (`TitleBar`, `Button`, `Input`, `Label`), including the settings dialog, metadata-source switch, server-paged candidate picker with scrollbar and page jump, and QR sign-in overlay |
| `src/settings.rs` | `Settings` model (size, language and appearance preferences with follow-system support, metadata source, NetEase AppID/PrivateKey), `.env`/environment/settings credential resolution, JSON persistence and config directory resolution |
| `src/chinese.rs` | OpenCC (`ferrous-opencc`) Simplified/Traditional conversion used for metadata and Traditional Chinese interface text |
| `src/i18n.rs` | English / Simplified Chinese text bundle, OpenCC-converted Traditional Chinese strings and status message formatting |
| `src/tags.rs` | Format-agnostic tag reading/writing (`load`, `write`, `CoverArt`, `TagFields`) |
| `src/musicbrainz.rs` | MusicBrainz server-paged recording search (`limit=10`, `offset`, `count`), JSON parsing, one-candidate-per-recording release selection, cover download |
| `src/netease.rs` | NetEase Open Platform client: RSA-SHA256 request signing, anonymous login, QR sign-in create/poll, search + detail enrichment, cover download, session persistence |
| `assets/TagTune.jpg`, `assets/TagTune.png`, `assets/TagTune.ico` | Original logo artwork, the rounded transparent PNG used in the UI, and the multi-size Windows icon embedded in the app and installer |
| `assets/themes/*.json` | Bundled official gpui-component v1.1.0 color themes (Ayu, Catppuccin, Everforest, Flexoki, Gruvbox, Solarized) |
| `tests/fixtures/` | Tiny audio files and a sample MusicBrainz response used by the tests |
