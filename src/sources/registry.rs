//! Registry of built-in query sources.

use std::sync::Arc;

use super::provider::{LyricProvider, MetadataProvider};
use super::{SourceDescriptor, SourceId};

#[derive(Clone)]
pub struct SourceEntry {
    pub descriptor: SourceDescriptor,
    pub metadata: Option<Arc<dyn MetadataProvider>>,
    pub lyrics: Option<Arc<dyn LyricProvider>>,
}

#[derive(Clone, Default)]
pub struct SourceRegistry {
    entries: Vec<SourceEntry>,
}

impl SourceRegistry {
    pub fn new(entries: Vec<SourceEntry>) -> Self {
        Self { entries }
    }

    pub fn builtin() -> Self {
        let musicbrainz = Arc::new(super::musicbrainz::MusicBrainzProvider);
        let netease = Arc::new(super::netease::NeteaseProvider);
        let lrclib = Arc::new(super::lrclib::LrclibProvider);
        Self::new(vec![
            SourceEntry {
                descriptor: super::musicbrainz::descriptor(),
                metadata: Some(musicbrainz),
                lyrics: None,
            },
            SourceEntry {
                descriptor: super::netease::descriptor(),
                metadata: Some(netease.clone()),
                lyrics: Some(netease),
            },
            SourceEntry {
                descriptor: super::lrclib::descriptor(),
                metadata: None,
                lyrics: Some(lrclib),
            },
        ])
    }

    fn sorted(&self, metadata: bool) -> Vec<&SourceDescriptor> {
        let mut descriptors: Vec<&SourceDescriptor> = self
            .entries
            .iter()
            .filter(|entry| {
                if metadata {
                    entry.metadata.is_some() && entry.descriptor.capabilities.metadata
                } else {
                    entry.lyrics.is_some() && entry.descriptor.capabilities.lyrics
                }
            })
            .map(|entry| &entry.descriptor)
            .collect();
        descriptors.sort_by_key(|descriptor| descriptor.order);
        descriptors
    }

    pub fn metadata_sources(&self) -> Vec<&SourceDescriptor> {
        self.sorted(true)
    }

    pub fn lyric_sources(&self) -> Vec<&SourceDescriptor> {
        self.sorted(false)
    }

    pub fn metadata(&self, id: &SourceId) -> Option<&dyn MetadataProvider> {
        self.entries
            .iter()
            .find(|entry| {
                &entry.descriptor.id == id && entry.descriptor.capabilities.metadata
            })
            .and_then(|entry| entry.metadata.as_deref())
    }

    pub fn metadata_arc(&self, id: &SourceId) -> Option<Arc<dyn MetadataProvider>> {
        self.entries
            .iter()
            .find(|entry| {
                &entry.descriptor.id == id && entry.descriptor.capabilities.metadata
            })
            .and_then(|entry| entry.metadata.clone())
    }

    pub fn lyrics(&self, id: &SourceId) -> Option<&dyn LyricProvider> {
        self.entries
            .iter()
            .find(|entry| {
                &entry.descriptor.id == id && entry.descriptor.capabilities.lyrics
            })
            .and_then(|entry| entry.lyrics.as_deref())
    }

    pub fn lyrics_arc(&self, id: &SourceId) -> Option<Arc<dyn LyricProvider>> {
        self.entries
            .iter()
            .find(|entry| {
                &entry.descriptor.id == id && entry.descriptor.capabilities.lyrics
            })
            .and_then(|entry| entry.lyrics.clone())
    }

    pub fn descriptor(&self, id: &SourceId) -> Option<&SourceDescriptor> {
        self.entries
            .iter()
            .find(|entry| &entry.descriptor.id == id)
            .map(|entry| &entry.descriptor)
    }

    #[allow(dead_code)]
    pub fn contains(&self, id: &SourceId) -> bool {
        self.entries.iter().any(|entry| &entry.descriptor.id == id)
    }

    pub fn default_metadata() -> SourceId {
        SourceId::new("musicbrainz")
    }

    pub fn default_lyrics() -> SourceId {
        SourceId::new("lrclib")
    }

    pub fn resolve_metadata_source(&self, id: &SourceId) -> SourceId {
        if self.metadata(id).is_some() {
            id.clone()
        } else {
            Self::default_metadata()
        }
    }

    pub fn resolve_lyrics_source(&self, id: &SourceId) -> SourceId {
        if self.lyrics(id).is_some() {
            id.clone()
        } else {
            Self::default_lyrics()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{
        LookupOutcome, MetadataQuery, MetadataSearchPage, PageRequest, SourceCapabilities,
        SourceError, SourceIcon,
    };
    use crate::sources::error::SourceErrorKind;
    use crate::sources::provider::{LyricProvider, MetadataProvider, ProviderContext};
    use crate::sources::{LyricQuery, MetadataCandidate};

    struct FakeMetadata {
        descriptor: SourceDescriptor,
    }

    impl MetadataProvider for FakeMetadata {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn validate(&self, _: &ProviderContext, _: &MetadataQuery) -> Result<(), SourceError> {
            Ok(())
        }
        fn search(
            &self,
            _: &ProviderContext,
            _: &MetadataQuery,
            _: &PageRequest,
        ) -> Result<MetadataSearchPage, SourceError> {
            Ok(MetadataSearchPage::default())
        }
        fn thumbnail(&self, _: &ProviderContext, _: &MetadataCandidate) -> Option<Vec<u8>> {
            None
        }
        fn resolve(
            &self,
            _: &ProviderContext,
            _: &MetadataCandidate,
        ) -> Result<LookupOutcome, SourceError> {
            Ok(LookupOutcome {
                title: String::new(),
                artist: String::new(),
                album: String::new(),
                album_artist: String::new(),
                year: String::new(),
                genre: String::new(),
                track: String::new(),
                disc: String::new(),
                cover: None,
                cover_error: None,
                score: 0,
            })
        }
    }

    struct FakeLyric {
        descriptor: SourceDescriptor,
    }

    impl LyricProvider for FakeLyric {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn validate(&self, _: &ProviderContext, _: &LyricQuery) -> Result<(), SourceError> {
            Ok(())
        }
        fn search(
            &self,
            _: &ProviderContext,
            _: &LyricQuery,
        ) -> Result<Vec<crate::sources::LyricCandidate>, SourceError> {
            Ok(Vec::new())
        }
    }

    fn descriptor(id: &str, order: u16, metadata: bool, lyrics: bool) -> SourceDescriptor {
        SourceDescriptor {
            id: SourceId::new(id),
            icon: SourceIcon::Badge("T"),
            order,
            capabilities: SourceCapabilities {
                metadata,
                lyrics,
                ..Default::default()
            },
            auth: None,
        }
    }

    #[test]
    fn registry_sorts_by_order_and_filters_capabilities() {
        let a = descriptor("a", 2, true, false);
        let b = descriptor("b", 1, true, true);
        let c = descriptor("c", 0, false, true);
        let registry = SourceRegistry::new(vec![
            SourceEntry {
                descriptor: a,
                metadata: Some(Arc::new(FakeMetadata {
                    descriptor: descriptor("a", 2, true, false),
                })),
                lyrics: None,
            },
            SourceEntry {
                descriptor: b,
                metadata: Some(Arc::new(FakeMetadata {
                    descriptor: descriptor("b", 1, true, true),
                })),
                lyrics: Some(Arc::new(FakeLyric {
                    descriptor: descriptor("b", 1, true, true),
                })),
            },
            SourceEntry {
                descriptor: c,
                metadata: None,
                lyrics: Some(Arc::new(FakeLyric {
                    descriptor: descriptor("c", 0, false, true),
                })),
            },
        ]);
        let meta: Vec<&str> = registry
            .metadata_sources()
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        assert_eq!(meta, vec!["b", "a"]);
        let lyric: Vec<&str> = registry
            .lyric_sources()
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        assert_eq!(lyric, vec!["c", "b"]);
        assert!(registry.metadata(&SourceId::new("c")).is_none());
        assert!(registry.lyrics(&SourceId::new("a")).is_none());
        assert!(registry.metadata(&SourceId::new("a")).is_some());
        assert!(registry.lyrics(&SourceId::new("b")).is_some());
    }

    #[test]
    fn resolve_falls_back_for_unknown_or_wrong_capability() {
        let registry = SourceRegistry::builtin();
        assert_eq!(
            registry.resolve_metadata_source(&SourceId::new("lrclib")),
            SourceId::new("musicbrainz")
        );
        assert_eq!(
            registry.resolve_lyrics_source(&SourceId::new("musicbrainz")),
            SourceId::new("lrclib")
        );
        assert_eq!(
            registry.resolve_metadata_source(&SourceId::new("nope")),
            SourceId::new("musicbrainz")
        );
        assert_eq!(
            registry.resolve_lyrics_source(&SourceId::new("netease")),
            SourceId::new("netease")
        );
    }

    #[test]
    fn capability_flags_gate_registry_membership() {
        let mut desc = descriptor("ghost", 0, true, true);
        desc.capabilities.metadata = false;
        desc.capabilities.lyrics = false;
        let provider_desc = desc.clone();
        let registry = SourceRegistry::new(vec![SourceEntry {
            descriptor: desc,
            metadata: Some(Arc::new(FakeMetadata {
                descriptor: provider_desc.clone(),
            })),
            lyrics: Some(Arc::new(FakeLyric {
                descriptor: provider_desc,
            })),
        }]);
        assert!(registry.metadata_sources().is_empty());
        assert!(registry.lyric_sources().is_empty());
        assert!(registry.metadata(&SourceId::new("ghost")).is_none());
        assert!(registry.lyrics(&SourceId::new("ghost")).is_none());
        assert_eq!(
            registry.resolve_metadata_source(&SourceId::new("ghost")),
            SourceId::new("musicbrainz")
        );
        assert_eq!(
            registry.resolve_lyrics_source(&SourceId::new("ghost")),
            SourceId::new("lrclib")
        );
    }

    #[test]
    fn builtin_has_expected_order_defaults_and_capabilities() {
        let registry = SourceRegistry::builtin();
        let meta: Vec<&str> = registry
            .metadata_sources()
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        assert_eq!(meta, vec!["musicbrainz", "netease"]);
        let lyric: Vec<&str> = registry
            .lyric_sources()
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        assert_eq!(lyric, vec!["lrclib", "netease"]);
        assert_eq!(SourceRegistry::default_metadata(), SourceId::new("musicbrainz"));
        assert_eq!(SourceRegistry::default_lyrics(), SourceId::new("lrclib"));

        let mb = registry.metadata_sources()[0].clone();
        assert_eq!(mb.icon, SourceIcon::Badge("MB"));
        assert!(mb.capabilities.metadata && mb.capabilities.metadata_paging);
        assert!(!mb.capabilities.lyrics && mb.auth.is_none());

        let lrc = registry.lyric_sources()[0].clone();
        assert_eq!(lrc.icon, SourceIcon::Badge("LRC"));
        assert!(lrc.capabilities.lyrics && lrc.capabilities.lyrics_download);
        assert!(!lrc.capabilities.metadata);

        let ne = registry.lyric_sources()[1].clone();
        assert_eq!(ne.id, SourceId::new("netease"));
        assert!(ne.capabilities.metadata && ne.capabilities.lyrics);
        assert_eq!(ne.auth, Some(crate::sources::AuthKind::QrLogin));
        assert!(registry.metadata(&ne.id).is_some());
        assert!(registry.lyrics(&ne.id).is_some());
        let _ = SourceErrorKind::Other;
    }
}
