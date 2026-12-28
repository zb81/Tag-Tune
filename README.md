<div align="center">

<img src="assets/TagTune.png" width="112" alt="Tag Tune logo" />

# Tag Tune

**A desktop audio tag editor built with [GPUI](https://gpui.rs) + [GPUI Kit](https://gpui-kit.com).**

[![Version](https://img.shields.io/badge/version-0.1.0-blue.svg)](Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey.svg)](#build)
[![Rust](https://img.shields.io/badge/Rust-2024-orange.svg?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![GPUI](https://img.shields.io/badge/UI-GPUI%20%2B%20GPUI%20Kit-purple.svg)](https://gpui.rs)

[English](README.md) · [简体中文](README.zh-CN.md)

</div>

## Screenshots

| Start | Editor | Settings |
| :---: | :---: | :---: |
| <img src="screenshots/start.png" width="280" alt="Start screen" /> | <img src="screenshots/editor.png" width="280" alt="Editor" /> | <img src="screenshots/settings.png" width="280" alt="Settings" /> |

## Usage

- **Open files / folders**: click *Open audio file* / *Open folder*, or drag and drop audio files or
  a folder onto the window. Opening a folder lists its songs in the left sidebar; click a row to
  edit it. The list supports search and the *No cover* / *No lyrics* filters.
- **Edit tags**: edit title, artist, album, album artist, genre, year, track, disc and comment.
  Change or remove the embedded cover, then click *Save changes* to write the file. *Revert* discards
  unsaved edits.
- **Metadata lookup**: choose **MusicBrainz** or **NetEase** in the lookup bar and click search.
  Pick a matching candidate to fill the form (cover art included). MusicBrainz uses Title + Artist;
  NetEase uses the song title and requires signing in with the NetEase QR code.
- **Lyrics lookup**: choose **LRCLIB** (default) or **NetEase** (requires QR sign-in) in the lyrics
  bar and click *Search lyrics*. Preview any candidate's lyrics, then click *Download* to save them
  as `<song file name>.lrc` next to the audio file. Candidates matching the song's album and/or
  duration are sorted first.
- **Settings**: adjust interface size, language, appearance, color theme and the NetEase account.

## Lookup sources

| Source | Used for | Endpoint / notes |
| --- | --- | --- |
| **MusicBrainz** | Song metadata | `https://musicbrainz.org/ws/2/recording` (covers from Cover Art Archive) |
| **NetEase Cloud Music** | Song metadata | NetEase Cloud Music Open Platform search API |
| **NetEase Cloud Music** | Lyrics | Open Platform song search + `/openapi/music/basic/song/lyric/get/v2`; requires credentials and QR sign-in; boundary JSON metadata lines are stripped |
| **LRCLIB** | Lyrics | `https://lrclib.net/api/search` (synced lyrics preferred, plain lyrics as fallback) |

## NetEase AppID / PrivateKey configuration

NetEase metadata and lyric lookup need an AppID and PrivateKey from the NetEase Cloud Music Open
Platform. Configure them in any of these ways (highest priority first):

1. **Environment variables**
   ```sh
   TAG_TUNE_NETEASE_APP_ID=your-app-id
   TAG_TUNE_NETEASE_PRIVATE_KEY=your-private-key
   ```
2. **`settings.json`** in the user config directory (`%APPDATA%\tag-tune\settings.json` on Windows,
   `~/Library/Application Support/tag-tune/settings.json` on macOS,
   `~/.config/tag-tune/settings.json` on Linux; override the directory with `TAG_TUNE_CONFIG_DIR`):
   ```json
   {
     "app_id": "your-app-id",
     "private_key": "your-private-key"
   }
   ```
3. **`.env`** in the config directory, current working directory or executable directory:
   ```sh
   TAG_TUNE_NETEASE_APP_ID=your-app-id
   TAG_TUNE_NETEASE_PRIVATE_KEY=your-private-key
   ```

After configuring the credentials, click *Sign in* and scan the QR code with the NetEase Cloud Music
app. The LRCLIB lyrics source does not require credentials or sign-in.

## Build

```sh
cargo run                          # open an empty editor
cargo run -- path/to/track.flac    # open an audio file
cargo test                         # run tests
```

## License

[MIT](LICENSE)
