//! Shared models for metadata and lyric query sources.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::tags::CoverArt;

/// Stable lowercase source identifier persisted in settings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub String);

impl SourceId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for SourceId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceIcon {
    Badge(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceCapabilities {
    pub metadata: bool,
    pub lyrics: bool,
    pub metadata_paging: bool,
    pub metadata_thumbnails: bool,
    pub metadata_resolution: bool,
    pub metadata_requires_artist: bool,
    pub lyrics_download: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthKind {
    QrLogin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDescriptor {
    pub id: SourceId,
    pub icon: SourceIcon,
    pub order: u16,
    pub capabilities: SourceCapabilities,
    pub auth: Option<AuthKind>,
}

/// Metadata filled in from one match.
#[derive(Clone, Debug, PartialEq)]
pub struct LookupOutcome {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    /// Release date as returned by the source, usually `YYYY-MM-DD`.
    pub year: String,
    pub genre: String,
    /// `number/total`, e.g. `1/10`; empty when the track number is not numeric.
    pub track: String,
    /// `position/total`, e.g. `2/2` or `1`; empty when unknown.
    pub disc: String,
    pub cover: Option<CoverArt>,
    pub cover_error: Option<String>,
    pub score: u32,
}

/// One selectable metadata result. The payload is provider-owned and only interpreted by the
/// provider that created it.
#[derive(Clone)]
pub struct MetadataCandidate {
    pub source: SourceId,
    pub outcome: LookupOutcome,
    pub payload: Arc<dyn Any + Send + Sync>,
}

impl MetadataCandidate {
    pub fn outcome(&self) -> &LookupOutcome {
        &self.outcome
    }

    pub fn outcome_mut(&mut self) -> &mut LookupOutcome {
        &mut self.outcome
    }
}

impl fmt::Debug for MetadataCandidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetadataCandidate")
            .field("source", &self.source)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

/// One lyric result from any source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricCandidate {
    pub source: SourceId,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<f64>,
    pub instrumental: bool,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}

impl LyricCandidate {
    /// Lyrics to preview and download: synced LRC when available, otherwise plain text.
    pub fn lyrics(&self) -> Option<&str> {
        if self.instrumental {
            return None;
        }
        self.synced_lyrics
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .or_else(|| {
                self.plain_lyrics
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
            })
    }

    pub fn has_synced_lyrics(&self) -> bool {
        !self.instrumental
            && self
                .synced_lyrics
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
    }

    pub fn has_lyrics(&self) -> bool {
        self.lyrics().is_some()
    }
}

impl Default for SourceId {
    fn default() -> Self {
        Self(String::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetadataQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageRequest {
    pub page: usize,
    pub page_size: u32,
}

#[derive(Clone, Debug, Default)]
pub struct MetadataSearchPage {
    pub candidates: Vec<MetadataCandidate>,
    pub total: usize,
    #[allow(dead_code)]
    pub page: usize,
    #[allow(dead_code)]
    pub page_size: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_id_roundtrips_as_plain_string() {
        let id = SourceId::new("lrclib");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"lrclib\"");
        let decoded: SourceId = serde_json::from_str("\"netease\"").unwrap();
        assert_eq!(decoded, SourceId::new("netease"));
        assert_eq!(id.as_str(), "lrclib");
        assert_eq!(id.to_string(), "lrclib");
    }

    #[test]
    fn lyric_candidate_prefers_synced_and_handles_empty() {
        let synced = LyricCandidate {
            synced_lyrics: Some("[00:00.00]synced".into()),
            plain_lyrics: Some("plain".into()),
            duration_secs: Some(200.0),
            ..Default::default()
        };
        assert_eq!(synced.lyrics(), Some("[00:00.00]synced"));
        assert!(synced.has_synced_lyrics());
        assert!(synced.has_lyrics());

        let plain = LyricCandidate {
            plain_lyrics: Some("plain".into()),
            ..Default::default()
        };
        assert_eq!(plain.lyrics(), Some("plain"));
        assert!(!plain.has_synced_lyrics());

        let instrumental = LyricCandidate {
            instrumental: true,
            synced_lyrics: Some("x".into()),
            plain_lyrics: Some("y".into()),
            ..Default::default()
        };
        assert_eq!(instrumental.lyrics(), None);
        assert!(!instrumental.has_lyrics());

        let blank = LyricCandidate {
            synced_lyrics: Some("  ".into()),
            plain_lyrics: Some("".into()),
            ..Default::default()
        };
        assert_eq!(blank.lyrics(), None);
    }
}
