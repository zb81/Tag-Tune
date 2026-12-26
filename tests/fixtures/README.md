# Test audio fixtures

Tiny audio files used only by the metadata tests. Each test copies a fixture into a temporary
directory before writing to it.

| File | Source | Purpose |
| --- | --- | --- |
| `empty.flac` | [lofty-rs test assets](https://github.com/Serial-ATA/lofty-rs/blob/main/lofty/tests/files/assets/zero/zero.flac) | Minimal untagged FLAC |
| `sample.flac` | [lofty-rs test assets](https://github.com/Serial-ATA/lofty-rs/blob/main/lofty/tests/files/assets/minimal/full_test.flac) | FLAC with existing tags |
| `sample.mp3` | [lofty-rs test assets](https://github.com/Serial-ATA/lofty-rs/blob/main/lofty/tests/files/assets/minimal/full_test.mp3) | MP3 with existing tags |
| `sample.m4a`, `sample.ogg`, `sample.opus`, `sample.wav` | Rune test fixtures (`crates/rune/tests/fixtures`) | Other tag containers (MP4 ilst, Vorbis comments, ID3v2) |
| `musicbrainz-search.json` | [MusicBrainz web service](https://musicbrainz.org/ws/2/recording?query=recording%3A%E4%B9%8C%E9%B8%A6%20AND%20artist%3A%E8%AE%B8%E5%B5%A9&fmt=json&limit=2) response, captured 2026-12-26 | Offline parser and mock-server tests for `recording:乌鸦 AND artist:许嵩` |

Both upstream projects are MIT licensed. MusicBrainz data is available under CC0 / the MusicBrainz
data licenses.
