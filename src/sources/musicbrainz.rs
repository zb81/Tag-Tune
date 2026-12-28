//! MusicBrainz metadata provider adapter.

use std::sync::{Arc, OnceLock};

use super::provider::{MetadataProvider, ProviderContext};
use super::{
    LookupOutcome, MetadataCandidate, MetadataQuery, MetadataSearchPage, PageRequest,
    SourceCapabilities, SourceDescriptor, SourceError, SourceErrorKind, SourceIcon, SourceId,
};
use crate::musicbrainz::{self, LookupCandidate};

pub struct MusicBrainzProvider;

pub struct MusicBrainzPayload {
    pub release_id: String,
}

fn source_id() -> SourceId {
    SourceId::new("musicbrainz")
}

pub fn descriptor() -> SourceDescriptor {
    SourceDescriptor {
        id: source_id(),
        icon: SourceIcon::Badge("MB"),
        order: 0,
        capabilities: SourceCapabilities {
            metadata: true,
            metadata_paging: true,
            metadata_thumbnails: true,
            metadata_resolution: true,
            ..Default::default()
        },
        auth: None,
    }
}

pub fn map_musicbrainz_error(source: &SourceId, message: String) -> SourceError {
    let lower = message.to_lowercase();
    let kind = if lower.contains("rate limit") || lower.contains("http 429") {
        SourceErrorKind::RateLimited
    } else if lower.contains("network error") {
        SourceErrorKind::Network
    } else if lower.contains("unexpected") {
        SourceErrorKind::InvalidResponse
    } else if message.starts_with("No ") || lower.contains("no close musicbrainz match") {
        SourceErrorKind::NoMatch
    } else {
        SourceErrorKind::Other
    };
    SourceError::with_detail(source.clone(), kind, message)
}

impl MetadataProvider for MusicBrainzProvider {
    fn descriptor(&self) -> &SourceDescriptor {
        static DESCRIPTOR: OnceLock<SourceDescriptor> = OnceLock::new();
        DESCRIPTOR.get_or_init(descriptor)
    }

    fn validate(&self, _ctx: &ProviderContext, query: &MetadataQuery) -> Result<(), SourceError> {
        if query.title.trim().is_empty() || query.artist.trim().is_empty() {
            Err(SourceError::new(
                source_id(),
                SourceErrorKind::InvalidQuery,
            ))
        } else {
            Ok(())
        }
    }

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &MetadataQuery,
        page: &PageRequest,
    ) -> Result<MetadataSearchPage, SourceError> {
        self.validate(ctx, query)?;
        let offset = (page.page as u32).saturating_mul(page.page_size);
        let result = musicbrainz::search(
            &query.title,
            &query.artist,
            offset,
            page.page_size,
        )
        .map_err(|message| map_musicbrainz_error(&source_id(), message))?;
        let candidates = result
            .candidates
            .into_iter()
            .map(|candidate| MetadataCandidate {
                source: source_id(),
                outcome: candidate.outcome,
                payload: Arc::new(MusicBrainzPayload {
                    release_id: candidate.release_id,
                }),
            })
            .collect();
        Ok(MetadataSearchPage {
            candidates,
            total: result.total,
            page: page.page,
            page_size: page.page_size,
        })
    }

    fn thumbnail(
        &self,
        _ctx: &ProviderContext,
        candidate: &MetadataCandidate,
    ) -> Option<Vec<u8>> {
        let payload = candidate.payload.downcast_ref::<MusicBrainzPayload>()?;
        let lookup = LookupCandidate {
            release_id: payload.release_id.clone(),
            outcome: candidate.outcome.clone(),
        };
        musicbrainz::fetch_thumbnail(&lookup)
    }

    fn resolve(
        &self,
        _ctx: &ProviderContext,
        candidate: &MetadataCandidate,
    ) -> Result<LookupOutcome, SourceError> {
        if candidate.source != source_id() {
            return Err(SourceError::new(
                source_id(),
                SourceErrorKind::InvalidCandidate,
            ));
        }
        let payload = candidate
            .payload
            .downcast_ref::<MusicBrainzPayload>()
            .ok_or_else(|| SourceError::new(source_id(), SourceErrorKind::InvalidCandidate))?;
        let lookup = LookupCandidate {
            release_id: payload.release_id.clone(),
            outcome: candidate.outcome.clone(),
        };
        Ok(musicbrainz::resolve_candidate(&lookup))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate_with_payload(payload: Arc<dyn std::any::Any + Send + Sync>) -> MetadataCandidate {
        MetadataCandidate {
            source: source_id(),
            outcome: LookupOutcome {
                title: "Song".into(),
                artist: "Artist".into(),
                album: String::new(),
                album_artist: String::new(),
                year: String::new(),
                genre: String::new(),
                track: String::new(),
                disc: String::new(),
                cover: None,
                cover_error: None,
                score: 100,
            },
            payload,
        }
    }

    #[test]
    fn descriptor_and_validation() {
        let provider = MusicBrainzProvider;
        let desc = provider.descriptor();
        assert_eq!(desc.id, SourceId::new("musicbrainz"));
        assert_eq!(desc.icon, SourceIcon::Badge("MB"));
        assert!(desc.capabilities.metadata && desc.capabilities.metadata_paging);
        assert!(!desc.capabilities.lyrics);
        let ctx = ProviderContext::default();
        for (title, artist) in [("", "A"), ("T", "")] {
            assert_eq!(
                provider
                    .validate(
                        &ctx,
                        &MetadataQuery {
                            title: title.into(),
                            artist: artist.into(),
                            album: String::new(),
                        }
                    )
                    .unwrap_err()
                    .kind,
                SourceErrorKind::InvalidQuery
            );
        }
    }

    #[test]
    fn maps_musicbrainz_errors() {
        let source = source_id();
        assert_eq!(
            map_musicbrainz_error(&source, "MusicBrainz rate limit reached (HTTP 429).".into()).kind,
            SourceErrorKind::RateLimited
        );
        assert_eq!(
            map_musicbrainz_error(&source, "Network error contacting MusicBrainz: x".into()).kind,
            SourceErrorKind::Network
        );
        assert_eq!(
            map_musicbrainz_error(&source, "Unexpected MusicBrainz response".into()).kind,
            SourceErrorKind::InvalidResponse
        );
        assert_eq!(
            map_musicbrainz_error(&source, "No MusicBrainz match found".into()).kind,
            SourceErrorKind::NoMatch
        );
        assert_eq!(
            map_musicbrainz_error(&source, "other".into()).kind,
            SourceErrorKind::Other
        );
    }

    #[test]
    fn rejects_wrong_payload_as_invalid_candidate() {
        let provider = MusicBrainzProvider;
        let ctx = ProviderContext::default();
        let candidate = candidate_with_payload(Arc::new(()));
        assert_eq!(
            provider.resolve(&ctx, &candidate).unwrap_err().kind,
            SourceErrorKind::InvalidCandidate
        );
        assert!(provider.thumbnail(&ctx, &candidate).is_none());
    }
}
