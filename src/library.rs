//! Folder scanning and the song list shown in the editor's leftmost column.
//!
//! [`scan_folder`] collects supported audio files below a folder (recursively) in natural path
//! order, and [`load_folder`] / [`songs_from_paths`] turn them into lightweight [`SongEntry`]
//! rows. Each row records whether the audio file embeds cover art and whether a lyric file with
//! the same file name sits next to it, which powers the "No cover" / "No lyrics" filters. Only
//! the Title, Artist and cover flag are read for the list; the full track is loaded when the
//! user selects a row.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::tags::{self, TagFields};

/// Lyric file extensions recognised next to an audio file, in order of preference.
const LYRIC_EXTENSIONS: &[&str] = &["lrc", "txt"];

/// One row of the folder song list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SongEntry {
    pub path: PathBuf,
    /// Tag title, or the file stem when the file has no title.
    pub title: String,
    /// Tag artist; may be empty.
    pub artist: String,
    /// File name including the extension, e.g. `03 - Midnight Drive.flac`.
    pub file_name: String,
    /// True when the audio file embeds cover art (covers are never loaded from the folder).
    pub has_cover: bool,
    /// True when a sibling lyric file with the same stem (`<stem>.lrc` or `<stem>.txt`) exists.
    pub has_lyrics: bool,
    /// The sibling lyric file that satisfied [`Self::has_lyrics`].
    pub lyrics_path: Option<PathBuf>,
    /// Lower-cased `title`, `artist` and `file_name` joined for fast case-insensitive search.
    search_key: String,
}

impl SongEntry {
    /// Builds an entry from raw tag values, falling back to the file stem for an empty title.
    #[cfg(test)]
    pub fn with_fields(path: PathBuf, title: &str, artist: &str) -> Self {
        Self::with_details(path, title, artist, false, None)
    }

    fn with_details(
        path: PathBuf,
        title: &str,
        artist: &str,
        has_cover: bool,
        lyrics_path: Option<PathBuf>,
    ) -> Self {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let stem = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name.clone());
        let title = title.trim();
        let title = if title.is_empty() {
            stem
        } else {
            title.to_string()
        };
        let artist = artist.trim().to_string();
        let search_key = format!(
            "{}\n{}\n{}",
            title.to_lowercase(),
            artist.to_lowercase(),
            file_name.to_lowercase()
        );
        let has_lyrics = lyrics_path.is_some();
        Self {
            path,
            title,
            artist,
            file_name,
            has_cover,
            has_lyrics,
            lyrics_path,
            search_key,
        }
    }

    /// Builds a row for a file whose full track (including its cover) was just loaded.
    pub fn from_loaded_fields(path: PathBuf, fields: &TagFields, has_cover: bool) -> Self {
        let lyrics_path = find_lyrics(&path);
        Self::with_details(path, &fields.title, &fields.artist, has_cover, lyrics_path)
    }

    /// Reads the lightweight summary of the file at `path` (title, artist, embedded-cover flag)
    /// and looks for a lyric file next to it.
    ///
    /// Files whose tags cannot be parsed still get a row (using the file name) so the user can
    /// try to open them and see the detailed error in the status bar.
    pub fn from_path(path: PathBuf) -> Self {
        let summary = tags::read_summary(&path).unwrap_or_default();
        let lyrics_path = find_lyrics(&path);
        Self::with_details(
            path,
            &summary.title,
            &summary.artist,
            summary.has_cover,
            lyrics_path,
        )
    }

    /// Refreshes the row after the track's tags were saved.
    pub fn refresh_from_fields(&mut self, fields: &TagFields) {
        *self = Self::with_details(
            self.path.clone(),
            &fields.title,
            &fields.artist,
            self.has_cover,
            self.lyrics_path.clone(),
        );
    }

    /// Secondary line shown under the title: the artist, or the file name when untagged.
    pub fn subtitle(&self) -> &str {
        if self.artist.is_empty() {
            &self.file_name
        } else {
            &self.artist
        }
    }

    /// Whether the row matches a lower-cased search query (title, artist or file name).
    pub fn matches_search(&self, lower_query: &str) -> bool {
        self.search_key.contains(lower_query)
    }
}

/// Recursively collects supported audio files below `folder`, sorted by relative path in
/// natural order (`2 - Song` before `10 - Song`). Hidden directories (dot-prefixed) and
/// directory symlinks are skipped; unreadable directories are ignored.
pub fn scan_folder(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_audio_files(folder, &mut files);
    files.sort_by(|a, b| {
        natural_cmp(&relative_key(folder, a), &relative_key(folder, b))
            .then_with(|| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()))
    });
    files
}

fn collect_audio_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            // `file_type()` does not follow symlinks, so symlinked directories are skipped here
            // and cannot create cycles.
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if !hidden {
                collect_audio_files(&path, out);
            }
        } else if file_type.is_file() && tags::is_audio_path(&path) {
            out.push(path);
        }
    }
}

/// Scans `folder` and reads the summary of every audio file in it for the song list.
pub fn load_folder(folder: &Path) -> Vec<SongEntry> {
    // Index lyric files once per directory instead of re-reading the folder for every song.
    let mut lyric_dirs: HashMap<PathBuf, HashMap<String, PathBuf>> = HashMap::new();
    scan_folder(folder)
        .into_iter()
        .map(|path| {
            let summary = tags::read_summary(&path).unwrap_or_default();
            let parent = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
            let lyrics_path = lyric_dirs
                .entry(parent)
                .or_insert_with_key(|dir| lyrics_index(dir))
                .get(&entry_key(&path))
                .cloned();
            SongEntry::with_details(
                path,
                &summary.title,
                &summary.artist,
                summary.has_cover,
                lyrics_path,
            )
        })
        .collect()
}

/// Builds song list entries for an explicit list of audio files (e.g. several dropped files).
pub fn songs_from_paths(paths: &[PathBuf]) -> Vec<SongEntry> {
    paths.iter().cloned().map(SongEntry::from_path).collect()
}

/// Finds a lyric file next to `audio_path` whose file name matches the audio file name
/// (same stem) and whose extension is `.lrc` or `.txt`. `.lrc` wins when both exist.
/// The comparison is case-insensitive on every platform.
pub fn find_lyrics(audio_path: &Path) -> Option<PathBuf> {
    let dir = audio_path.parent().unwrap_or_else(|| Path::new(""));
    lyrics_index(dir).get(&entry_key(audio_path)).cloned()
}

/// Maps lower-cased lyric-file stems in `dir` to their path, preferring `.lrc` over `.txt`.
fn lyrics_index(dir: &Path) -> HashMap<String, PathBuf> {
    let mut index: HashMap<String, PathBuf> = HashMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return index;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let is_supported = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                LYRIC_EXTENSIONS
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(ext))
            });
        if !is_supported {
            continue;
        }
        let key = entry_key(&path);
        let prefer = match index.get(&key) {
            None => true,
            Some(existing) => !is_lrc(existing) && is_lrc(&path),
        };
        if prefer {
            index.insert(key, path);
        }
    }
    index
}

fn is_lrc(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lrc"))
}

/// Lower-cased file stem used to pair an audio file with its lyric file.
fn entry_key(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn relative_key(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Case-insensitive natural comparison: digit runs compare by numeric value, other characters
/// case-insensitively.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut xs = String::new();
                while let Some(c) = a.next_if(char::is_ascii_digit) {
                    xs.push(c);
                }
                let mut ys = String::new();
                while let Some(c) = b.next_if(char::is_ascii_digit) {
                    ys.push(c);
                }
                let xt = xs.trim_start_matches('0');
                let yt = ys.trim_start_matches('0');
                let order = xt
                    .len()
                    .cmp(&yt.len())
                    .then_with(|| xt.cmp(yt))
                    .then_with(|| xs.len().cmp(&ys.len()));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                a.next();
                b.next();
                let xl = x.to_ascii_lowercase();
                let yl = y.to_ascii_lowercase();
                if xl != yl {
                    return xl.cmp(&yl);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, AtomicOrdering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tag-tune-library-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn copy_fixture(&self, fixture: &str, relative: &str) -> PathBuf {
            let dest = self.path.join(relative);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            let src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(fixture);
            fs::copy(src, &dest).unwrap();
            dest
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn natural_order_compares_numbers_by_value() {
        let mut names = vec![
            "10 - Ten.flac",
            "2 - Two.flac",
            "1 - One.flac",
            "02 - Two b.flac",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "1 - One.flac",
                "2 - Two.flac",
                "02 - Two b.flac",
                "10 - Ten.flac"
            ]
        );
        assert_eq!(natural_cmp("a/b", "A/c"), Ordering::Less);
    }

    #[test]
    fn scan_folder_is_recursive_sorted_and_audio_only() {
        let dir = TempDir::new();
        dir.copy_fixture("sample.flac", "10 - Ten.flac");
        dir.copy_fixture("sample.mp3", "2 - Two.mp3");
        dir.copy_fixture("sample.flac", "Disc 2/1 - One.flac");
        fs::write(dir.path.join("notes.txt"), "not audio").unwrap();
        fs::write(dir.path.join("cover.jpg"), [0u8; 4]).unwrap();
        dir.copy_fixture("sample.flac", ".hidden/ignored.flac");

        let files = scan_folder(&dir.path);
        let names: Vec<String> = files
            .iter()
            .map(|path| relative_key(&dir.path, path))
            .collect();
        assert_eq!(
            names,
            vec!["2 - Two.mp3", "10 - Ten.flac", "Disc 2/1 - One.flac"]
        );
    }

    #[test]
    fn lyrics_must_be_siblings_with_the_same_file_name() {
        let dir = TempDir::new();
        let song = dir.copy_fixture("sample.flac", "song.flac");
        // No lyric file yet.
        assert_eq!(find_lyrics(&song), None);

        // A `.txt` with the same stem counts; `.lrc` is preferred when both exist.
        let txt = dir.path.join("song.txt");
        fs::write(&txt, "[00:00]lyrics").unwrap();
        assert_eq!(find_lyrics(&song), Some(txt.clone()));
        let lrc = dir.path.join("song.lrc");
        fs::write(&lrc, "[00:00]lyrics").unwrap();
        assert_eq!(find_lyrics(&song), Some(lrc.clone()));

        // Matching is case-insensitive, but the stem must match exactly.
        let loud = dir.copy_fixture("sample.flac", "LOUD.flac");
        let loud_lrc = dir.path.join("loud.LRC");
        fs::write(&loud_lrc, "[00:00]lyrics").unwrap();
        assert_eq!(find_lyrics(&loud), Some(loud_lrc));

        let other = dir.copy_fixture("sample.flac", "other.flac");
        fs::write(dir.path.join("other.flac.lrc"), "[00:00]different stem").unwrap();
        fs::write(dir.path.join("other.bak.lrc"), "[00:00]different stem").unwrap();
        assert_eq!(find_lyrics(&other), None);

        // Unrelated `cover.jpg`/`notes.txt` files in the same folder are ignored.
        assert_eq!(
            find_lyrics(&dir.copy_fixture("sample.flac", "cover.flac")),
            None
        );
    }

    #[test]
    fn load_folder_reports_cover_flag_lyrics_and_search_fields() {
        let dir = TempDir::new();
        let covered = dir.copy_fixture("sample.flac", "a.flac");
        dir.copy_fixture("empty.flac", "b.flac");
        fs::write(dir.path.join("b.lrc"), "[00:00]lyrics").unwrap();

        let songs = load_folder(&dir.path);
        assert_eq!(songs.len(), 2);

        // The cover flag is derived from the file's embedded pictures, not sibling image files.
        let cover_embedded = tags::load(&covered).unwrap().cover.is_some();
        assert_eq!(songs[0].has_cover, cover_embedded);
        assert!(!songs[1].has_cover, "empty.flac has no embedded cover");
        assert!(songs[1].lyrics_path.is_some());
        assert!(songs[1].has_lyrics);
        assert!(!songs[0].has_lyrics);
        // Sibling images never count as cover art: `empty.flac` stays without a cover even
        // when a `cover.jpg` sits in the same folder.
        fs::write(dir.path.join("cover.jpg"), [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        assert!(!SongEntry::from_path(dir.path.join("b.flac")).has_cover);

        // Fallbacks and search key.
        let row = &songs[1];
        assert_eq!(row.title, "b");
        assert_eq!(row.artist, "");
        assert_eq!(row.subtitle(), "b.flac");
        assert!(row.matches_search("b.flac"));
        assert!(row.matches_search(&"B.FLAC".to_lowercase()));
        assert!(!row.matches_search("a.flac"));
        assert!(songs[0].matches_search(&songs[0].artist.to_lowercase()));

        // Saving new title/artist keeps the cover/lyrics flags and refreshes search text.
        let mut row = songs[1].clone();
        row.refresh_from_fields(&TagFields {
            title: "  New Title ".into(),
            artist: "New Artist".into(),
            ..TagFields::default()
        });
        assert_eq!(row.title, "New Title");
        assert_eq!(row.artist, "New Artist");
        assert_eq!(row.subtitle(), "New Artist");
        assert!(row.has_lyrics);
        assert!(row.matches_search("new title"));
        assert!(row.matches_search("new artist"));
        // The file name is unchanged, so it still matches the refreshed search text.
        assert!(row.matches_search("b.flac"));
        assert!(!row.matches_search("a.flac"));
    }
}
