//! Audio metadata (tag) reading and writing for MP3, FLAC, OGG Vorbis, Opus, M4A/MP4, WAV and
//! the other formats supported by `lofty`.
//!
//! The editor exposes a small, format-agnostic [`TagFields`] model plus [`CoverArt`]. [`load`]
//! reads the primary tag of a file; [`write`] updates that tag in place while leaving unknown
//! fields, other tag types and the audio stream untouched.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{FileType, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};

/// File extensions shown in the audio picker and accepted when dropping files.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "mp4", "wav", "aiff", "aif", "ape", "mpc", "wv",
    "spx", "aac", "dsf",
];

/// Whether `path` has one of the audio extensions the editor opens.
pub fn is_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            AUDIO_EXTENSIONS
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(ext))
        })
}

/// A user-facing metadata error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagError(pub String);

impl TagError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for TagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TagError {}

/// Editable text fields of a track. Track and disc accept `"3"` or `"3/12"`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagFields {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: String,
    pub track: String,
    pub disc: String,
    pub comment: String,
}

impl TagFields {
    /// Reads the fields from a generic tag, using empty strings for absent values.
    pub fn from_tag(tag: &Tag) -> Self {
        Self {
            title: tag
                .title()
                .map_or_else(String::new, |v| v.trim().to_string()),
            artist: tag
                .artist()
                .map_or_else(String::new, |v| v.trim().to_string()),
            album: tag
                .album()
                .map_or_else(String::new, |v| v.trim().to_string()),
            album_artist: tag
                .get_string(ItemKey::AlbumArtist)
                .unwrap_or("")
                .trim()
                .to_string(),
            genre: tag
                .genre()
                .map_or_else(String::new, |v| v.trim().to_string()),
            year: tag
                .get_string(ItemKey::RecordingDate)
                .or_else(|| tag.get_string(ItemKey::Year))
                .unwrap_or("")
                .trim()
                .to_string(),
            track: format_position(tag.track(), tag.track_total()),
            disc: format_position(tag.disk(), tag.disk_total()),
            comment: tag
                .comment()
                .map_or_else(String::new, |v| v.trim().to_string()),
        }
    }

    /// Returns a copy with leading and trailing whitespace removed from every field.
    pub fn trimmed(&self) -> Self {
        Self {
            title: self.title.trim().to_string(),
            artist: self.artist.trim().to_string(),
            album: self.album.trim().to_string(),
            album_artist: self.album_artist.trim().to_string(),
            genre: self.genre.trim().to_string(),
            year: self.year.trim().to_string(),
            track: self.track.trim().to_string(),
            disc: self.disc.trim().to_string(),
            comment: self.comment.trim().to_string(),
        }
    }

    /// True when every text field is empty.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

fn format_position(number: Option<u32>, total: Option<u32>) -> String {
    match (number, total) {
        (Some(number), Some(total)) => format!("{number}/{total}"),
        (Some(number), None) => number.to_string(),
        (None, _) => String::new(),
    }
}

/// Parses `"3"` or `"3/12"` into `(number, optional total)`. Empty input yields `None`.
pub fn parse_position(text: &str, label: &str) -> Result<Option<(u32, Option<u32>)>, TagError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let invalid = || TagError::new(format!("{label} must look like 3 or 3/12"));
    let mut parts = text.split('/');
    let number = parts.next().unwrap_or("").trim();
    let number: u32 = number.parse().map_err(|_| invalid())?;
    let total = match parts.next() {
        None => None,
        Some(rest) => {
            let rest = rest.trim();
            if rest.is_empty() {
                None
            } else {
                Some(rest.parse::<u32>().map_err(|_| invalid())?)
            }
        }
    };
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(Some((number, total)))
}

/// Embedded cover art: image bytes plus MIME type and optional description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverArt {
    pub data: Vec<u8>,
    pub mime: String,
    pub description: Option<String>,
}

impl CoverArt {
    /// Creates cover art from encoded image bytes, validating a supported image signature.
    pub fn new(data: Vec<u8>) -> Result<Self, TagError> {
        let mime = detect_image_mime(&data).ok_or_else(|| {
            TagError::new("Unsupported cover image. Use PNG, JPEG, GIF, BMP or TIFF.")
        })?;
        Ok(Self {
            data,
            mime: mime.to_string(),
            description: Some("Cover".to_string()),
        })
    }

    /// Reads and validates a cover image from disk.
    pub fn from_file(path: &Path) -> Result<Self, TagError> {
        let data = fs::read(path).map_err(|e| {
            TagError::new(format!(
                "Could not read cover image {}: {e}",
                path.display()
            ))
        })?;
        Self::new(data)
    }

    fn to_picture(&self) -> Picture {
        Picture::unchecked(self.data.clone())
            .pic_type(PictureType::CoverFront)
            .mime_type(MimeType::from_str(&self.mime))
            .description(self.description.clone().unwrap_or_default())
            .build()
    }

    fn from_picture(picture: &Picture) -> Self {
        let mime = picture
            .mime_type()
            .map(|mime| mime.as_str().to_string())
            .or_else(|| detect_image_mime(picture.data()).map(str::to_string))
            .unwrap_or_else(|| "application/octet-stream".to_string());
        Self {
            data: picture.data().to_vec(),
            mime,
            description: picture.description().map(str::to_string),
        }
    }
}

/// Detects common cover image formats from their magic bytes.
pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.starts_with(&[0x49, 0x49, 0x2A, 0x00])
        || bytes.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
    {
        Some("image/tiff")
    } else {
        None
    }
}

/// How [`write`] should treat the file's pictures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoverChange {
    /// Leave existing pictures as they are.
    Keep,
    /// Replace all pictures with this front cover.
    Replace(CoverArt),
    /// Remove all embedded pictures.
    Remove,
}

/// Audio stream properties shown alongside the tags.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioInfo {
    pub duration_secs: f64,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate_hz: Option<u32>,
    pub channels: Option<u8>,
    pub bit_depth: Option<u8>,
}

impl AudioInfo {
    /// Duration and bitrate, e.g. `3:24 · 320 kbps`.
    pub fn headline(&self) -> String {
        let mut parts = Vec::new();
        if self.duration_secs > 0.0 {
            let total = self.duration_secs.round() as u64;
            parts.push(format!("{}:{:02}", total / 60, total % 60));
        }
        if let Some(kbps) = self.bitrate_kbps.filter(|&v| v > 0) {
            parts.push(format!("{kbps} kbps"));
        }
        parts.join(" · ")
    }

    /// Stream format details, e.g. `24-bit · 44.1 kHz · Stereo`.
    pub fn detail(&self) -> String {
        let mut parts = Vec::new();
        if let Some(bits) = self.bit_depth.filter(|&v| v > 0) {
            parts.push(format!("{bits}-bit"));
        }
        if let Some(hz) = self.sample_rate_hz.filter(|&v| v > 0) {
            let khz = hz as f64 / 1000.0;
            if (khz.fract()).abs() < 0.005 {
                parts.push(format!("{khz:.0} kHz"));
            } else {
                parts.push(format!("{khz:.1} kHz"));
            }
        }
        if let Some(channels) = self.channels.filter(|&v| v > 0) {
            parts.push(match channels {
                1 => "Mono".to_string(),
                2 => "Stereo".to_string(),
                n => format!("{n} channels"),
            });
        }
        parts.join(" · ")
    }

    /// A compact one-line summary, e.g. `3:24 · 320 kbps · 24-bit · 44.1 kHz · Stereo`.
    #[cfg(test)]
    pub fn summary(&self) -> String {
        [self.headline(), self.detail()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Everything [`load`] reads from an audio file.
#[derive(Clone, Debug)]
pub struct LoadedTrack {
    pub path: PathBuf,
    /// Human-readable format name, e.g. `MP3` or `FLAC`.
    pub format: String,
    pub fields: TagFields,
    pub cover: Option<CoverArt>,
    pub audio: Option<AudioInfo>,
}

fn format_label(file_type: FileType) -> &'static str {
    match file_type {
        FileType::Mpeg => "MP3",
        FileType::Flac => "FLAC",
        FileType::Vorbis => "Ogg Vorbis",
        FileType::Opus => "Opus",
        FileType::Mp4 => "M4A / MP4",
        FileType::Wav => "WAV",
        FileType::Aiff => "AIFF",
        FileType::Ape => "APE",
        FileType::Aac => "AAC",
        FileType::Mpc => "Musepack",
        FileType::WavPack => "WavPack",
        FileType::Speex => "Speex",
        FileType::Dff => "DSF (DFF)",
        FileType::Dsf => "DSF",
        _ => "Audio",
    }
}

fn probe(path: &Path) -> Result<lofty::file::TaggedFile, TagError> {
    let probe = Probe::open(path)
        .map_err(|e| TagError::new(format!("Could not open {}: {e}", path.display())))?;
    let probe = probe
        .guess_file_type()
        .map_err(|e| TagError::new(format!("Could not read {}: {e}", path.display())))?;
    probe.read().map_err(|e| {
        TagError::new(format!(
            "{} is not a supported audio file: {e}",
            path.display()
        ))
    })
}

/// Lightweight tag information read for one song list row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackSummary {
    pub title: String,
    pub artist: String,
    /// Whether the file embeds at least one cover picture.
    pub has_cover: bool,
}

/// Reads only the Title, Artist and embedded-cover flag of `path` for the song list.
///
/// Audio properties are skipped. The cover flag comes from the file's own embedded pictures;
/// picture bytes are parsed but not kept. Files without a readable tag yield empty strings;
/// files that cannot be parsed at all return an error.
pub fn read_summary(path: impl AsRef<Path>) -> Result<TrackSummary, TagError> {
    let path = path.as_ref();
    let options = ParseOptions::new().read_properties(false);
    let tagged = Probe::open(path)
        .map_err(|e| TagError::new(format!("Could not open {}: {e}", path.display())))?
        .options(options)
        .guess_file_type()
        .map_err(|e| TagError::new(format!("Could not read {}: {e}", path.display())))?
        .read()
        .map_err(|e| {
            TagError::new(format!(
                "{} is not a supported audio file: {e}",
                path.display()
            ))
        })?;
    let Some(tag) = tagged.primary_tag() else {
        return Ok(TrackSummary::default());
    };
    let fields = TagFields::from_tag(tag);
    Ok(TrackSummary {
        title: fields.title,
        artist: fields.artist,
        has_cover: !tag.pictures().is_empty(),
    })
}

/// Reads the primary tag, cover art and audio properties of `path`.
pub fn load(path: impl AsRef<Path>) -> Result<LoadedTrack, TagError> {
    let path = path.as_ref();
    let tagged = probe(path)?;
    let file_type = tagged.file_type();
    let tag = tagged.primary_tag();
    let fields = tag.map(TagFields::from_tag).unwrap_or_default();
    let cover = tag.and_then(|tag| {
        tag.pictures()
            .iter()
            .find(|picture| picture.pic_type() == PictureType::CoverFront)
            .or_else(|| tag.pictures().first())
            .map(CoverArt::from_picture)
    });
    let properties = tagged.properties();
    let bitrate = properties
        .audio_bitrate()
        .or_else(|| properties.overall_bitrate());
    let audio = Some(AudioInfo {
        duration_secs: properties.duration().as_secs_f64(),
        bitrate_kbps: bitrate,
        sample_rate_hz: properties.sample_rate(),
        channels: properties.channels(),
        bit_depth: properties.bit_depth(),
    });
    Ok(LoadedTrack {
        path: path.to_path_buf(),
        format: format_label(file_type).to_string(),
        fields,
        cover,
        audio,
    })
}

fn set_text(
    tag: &mut Tag,
    value: &str,
    set: impl FnOnce(&mut Tag, String),
    remove: impl FnOnce(&mut Tag),
) {
    let value = value.trim();
    if value.is_empty() {
        remove(tag);
    } else {
        set(tag, value.to_string());
    }
}

fn apply_track(tag: &mut Tag, value: Option<(u32, Option<u32>)>) {
    match value {
        Some((number, total)) => {
            tag.set_track(number);
            match total {
                Some(total) => tag.set_track_total(total),
                None => tag.remove_track_total(),
            }
        }
        None => {
            tag.remove_track();
            tag.remove_track_total();
        }
    }
}

fn apply_disc(tag: &mut Tag, value: Option<(u32, Option<u32>)>) {
    match value {
        Some((number, total)) => {
            tag.set_disk(number);
            match total {
                Some(total) => tag.set_disk_total(total),
                None => tag.remove_disk_total(),
            }
        }
        None => {
            tag.remove_disk();
            tag.remove_disk_total();
        }
    }
}

fn apply_fields(
    tag: &mut Tag,
    fields: &TagFields,
    track: Option<(u32, Option<u32>)>,
    disc: Option<(u32, Option<u32>)>,
) {
    set_text(
        tag,
        &fields.title,
        |t, v| t.set_title(v),
        |t| t.remove_title(),
    );
    set_text(
        tag,
        &fields.artist,
        |t, v| t.set_artist(v),
        |t| t.remove_artist(),
    );
    set_text(
        tag,
        &fields.album,
        |t, v| t.set_album(v),
        |t| t.remove_album(),
    );
    set_text(
        tag,
        &fields.genre,
        |t, v| t.set_genre(v),
        |t| t.remove_genre(),
    );
    set_text(
        tag,
        &fields.comment,
        |t, v| t.set_comment(v),
        |t| t.remove_comment(),
    );

    let album_artist = fields.album_artist.trim();
    if album_artist.is_empty() {
        tag.remove_key(ItemKey::AlbumArtist);
    } else {
        tag.insert_text(ItemKey::AlbumArtist, album_artist.to_string());
    }

    let year = fields.year.trim();
    if year.is_empty() {
        tag.remove_key(ItemKey::RecordingDate);
        tag.remove_key(ItemKey::Year);
    } else {
        tag.insert_text(ItemKey::RecordingDate, year.to_string());
    }

    apply_track(tag, track);
    apply_disc(tag, disc);
}

/// Writes `fields` into the primary tag of the audio file at `path` and applies `cover`.
///
/// Empty fields are removed from the tag; non-empty fields replace existing values. Other
/// items already in the tag (composer, replay gain, lyrics, …) and other tag types in the file
/// are left alone. `lofty` rewrites only the tag region, so the audio stream is preserved.
///
/// # Errors
///
/// Returns [`TagError`] when the file is missing or not an audio format with a writable primary
/// tag, when the track/disc fields are malformed, or when the file cannot be written.
pub fn write(path: &Path, fields: &TagFields, cover: &CoverChange) -> Result<(), TagError> {
    let fields = fields.trimmed();
    let track = parse_position(&fields.track, "Track")?;
    let disc = parse_position(&fields.disc, "Disc")?;

    // Validate the cover bytes before touching the file.
    if let CoverChange::Replace(art) = cover {
        if detect_image_mime(&art.data).is_none() {
            return Err(TagError::new(
                "Unsupported cover image. Use PNG, JPEG, GIF, BMP or TIFF.",
            ));
        }
    }

    let tagged = probe(path)?;
    let file_type = tagged.file_type();
    let tag_type = tagged.primary_tag_type();
    if !file_type.tag_support(tag_type).is_writable() {
        return Err(TagError::new(format!(
            "{} files do not support writing {:?} tags",
            format_label(file_type),
            tag_type
        )));
    }

    let mut tag = match tagged.primary_tag() {
        Some(existing) => existing.clone(),
        None => Tag::new(tag_type),
    };
    apply_fields(&mut tag, &fields, track, disc);

    match cover {
        CoverChange::Keep => {}
        CoverChange::Remove => {
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
        }
        CoverChange::Replace(art) => {
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
            tag.push_picture(art.to_picture());
        }
    }

    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| TagError::new(format!("Could not write tags to {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    struct TempCopy {
        path: PathBuf,
    }

    impl TempCopy {
        fn new(fixture: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("tag-tune-tags-{}-{id}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(fixture);
            fs::copy(fixture_path(fixture), &path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempCopy {
        fn drop(&mut self) {
            if let Some(dir) = self.path.parent() {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    fn logo_png() -> Vec<u8> {
        fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("TagTune.png"),
        )
        .unwrap()
    }

    fn sample_fields() -> TagFields {
        TagFields {
            title: "Midnight Drive".into(),
            artist: "林间乐队".into(),
            album: "Night Sessions".into(),
            album_artist: "Various Artists".into(),
            genre: "Electronic".into(),
            year: "2024-05-01".into(),
            track: "3/12".into(),
            disc: "1/2".into(),
            comment: "Ripped from CD".into(),
        }
    }

    #[test]
    fn roundtrips_text_and_cover_across_formats() {
        let cover = CoverArt::new(logo_png()).unwrap();
        assert_eq!(cover.mime, "image/png");
        for fixture in [
            "empty.flac",
            "sample.flac",
            "sample.mp3",
            "sample.ogg",
            "sample.opus",
            "sample.m4a",
            "sample.wav",
        ] {
            let copy = TempCopy::new(fixture);
            let fields = sample_fields();
            write(&copy.path, &fields, &CoverChange::Replace(cover.clone()))
                .unwrap_or_else(|e| panic!("{fixture}: {e}"));
            let loaded = load(&copy.path).unwrap_or_else(|e| panic!("{fixture}: {e}"));
            assert_eq!(loaded.fields, fields, "{fixture} text fields");
            let got = loaded
                .cover
                .unwrap_or_else(|| panic!("{fixture}: cover missing"));
            assert_eq!(got.data, cover.data, "{fixture} cover bytes");
            assert_eq!(got.mime, "image/png", "{fixture} cover mime");
            assert!(
                loaded
                    .audio
                    .as_ref()
                    .is_some_and(|a| a.sample_rate_hz.is_some() || a.duration_secs > 0.0),
                "{fixture}: audio properties still readable"
            );
        }
    }

    #[test]
    fn partial_updates_keep_cover_and_unknown_fields() {
        let cover = CoverArt::new(logo_png()).unwrap();
        for fixture in ["sample.mp3", "sample.flac"] {
            let copy = TempCopy::new(fixture);

            // Put extra items into the file that the editor does not manage.
            let tagged = probe(&copy.path).unwrap();
            let mut existing = match tagged.primary_tag() {
                Some(tag) => tag.clone(),
                None => Tag::new(tagged.primary_tag_type()),
            };
            existing.insert_text(ItemKey::Composer, "J. S. Bach".into());
            existing.insert_text(ItemKey::Isrc, "USXYZ1234567".into());
            existing
                .save_to_path(&copy.path, WriteOptions::default())
                .unwrap();

            let fields = sample_fields();
            write(&copy.path, &fields, &CoverChange::Replace(cover.clone())).unwrap();

            // Keep the cover while changing only the title and track.
            let mut second = fields.clone();
            second.title = "New Title".into();
            second.track = "7".into();
            write(&copy.path, &second, &CoverChange::Keep).unwrap();
            let after = load(&copy.path).unwrap();
            assert_eq!(after.fields.title, "New Title", "{fixture}");
            assert_eq!(after.fields.track, "7", "{fixture}");
            assert_eq!(
                parse_position(&after.fields.track, "Track").unwrap(),
                Some((7, None)),
                "{fixture}"
            );
            assert_eq!(after.cover.as_ref().unwrap().data, cover.data, "{fixture}");

            let tagged = probe(&copy.path).unwrap();
            let primary = tagged.primary_tag().unwrap();
            assert_eq!(
                primary.get_string(ItemKey::Composer),
                Some("J. S. Bach"),
                "{fixture}"
            );
            assert_eq!(
                primary.get_string(ItemKey::Isrc),
                Some("USXYZ1234567"),
                "{fixture}"
            );

            // Removing the cover empties the picture list while leaving text tags intact.
            write(&copy.path, &second, &CoverChange::Remove).unwrap();
            let after_remove = load(&copy.path).unwrap();
            assert!(after_remove.cover.is_none(), "{fixture}");
            assert_eq!(after_remove.fields, second, "{fixture}");
        }
    }

    #[test]
    fn clearing_every_field_removes_the_tag() {
        let copy = TempCopy::new("sample.flac");
        write(
            &copy.path,
            &sample_fields(),
            &CoverChange::Replace(CoverArt::new(logo_png()).unwrap()),
        )
        .unwrap();
        write(&copy.path, &TagFields::default(), &CoverChange::Remove).unwrap();
        let loaded = load(&copy.path).unwrap();
        assert!(loaded.fields.is_empty(), "fields: {:?}", loaded.fields);
        assert!(loaded.cover.is_none());
        // The audio itself is still a valid FLAC stream.
        assert!(loaded.audio.is_some());
    }

    #[test]
    fn rejects_bad_positions_and_non_audio_files() {
        assert_eq!(parse_position("", "Track").unwrap(), None);
        assert_eq!(parse_position(" 3 ", "Track").unwrap(), Some((3, None)));
        assert_eq!(
            parse_position("3/12", "Track").unwrap(),
            Some((3, Some(12)))
        );
        assert_eq!(parse_position("3/", "Track").unwrap(), Some((3, None)));
        assert!(parse_position("three", "Track").is_err());
        assert!(parse_position("3/12/1", "Track").is_err());
        assert!(parse_position("3/x", "Track").is_err());

        let dir = std::env::temp_dir().join(format!("tag-tune-tags-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("notes.mp3");
        fs::write(&bad, b"this is not an audio file").unwrap();
        let err = load(&bad).unwrap_err();
        assert!(err.0.contains("supported audio"), "unexpected error: {err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_art_requires_a_supported_image_signature() {
        assert!(CoverArt::new(b"hello world".to_vec()).is_err());
        assert_eq!(detect_image_mime(&logo_png()), Some("image/png"));
        // A minimal JPEG signature is enough for MIME detection and cover validation.
        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
        assert_eq!(detect_image_mime(&jpg), Some("image/jpeg"));
        let cover = CoverArt::new(jpg.to_vec()).unwrap();
        assert_eq!(cover.mime, "image/jpeg");
    }
}
