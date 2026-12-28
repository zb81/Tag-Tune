//! NetEase Cloud Music metadata, lyrics and auth provider adapter.

use std::sync::{Arc, OnceLock};

use super::provider::{LyricProvider, MetadataProvider, ProviderContext};
use super::{
    AuthKind, LookupOutcome, LyricCandidate, LyricQuery, MetadataCandidate, MetadataQuery,
    MetadataSearchPage, PageRequest, SourceCapabilities, SourceDescriptor, SourceError,
    SourceErrorKind, SourceIcon, SourceId,
};
use crate::netease::{self, NeteaseCandidate, NeteaseError, NeteaseLyric};

pub struct NeteaseProvider;

fn source_id() -> SourceId {
    SourceId::new("netease")
}

pub fn descriptor() -> SourceDescriptor {
    SourceDescriptor {
        id: source_id(),
        icon: SourceIcon::Badge("NE"),
        order: 1,
        capabilities: SourceCapabilities {
            metadata: true,
            lyrics: true,
            metadata_paging: true,
            metadata_thumbnails: true,
            metadata_resolution: true,
            metadata_requires_artist: false,
            lyrics_download: true,
        },
        auth: Some(AuthKind::QrLogin),
    }
}

pub fn map_netease_error(source: &SourceId, err: NeteaseError) -> SourceError {
    match err {
        NeteaseError::LoginRequired => SourceError::new(source.clone(), SourceErrorKind::LoginRequired),
        NeteaseError::NotAuthorized(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::NotAuthorized, detail)
        }
        NeteaseError::Api { code, message } => SourceError::with_detail(
            source.clone(),
            SourceErrorKind::Other,
            format!("API error ({code}): {message}"),
        ),
        NeteaseError::InvalidConfig(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::MissingConfig, detail)
        }
        NeteaseError::InvalidResponse(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::InvalidResponse, detail)
        }
        NeteaseError::Network(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::Network, detail)
        }
        NeteaseError::NoMatch(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::NoMatch, detail)
        }
    }
}

pub(crate) fn netease_lyric_candidate(item: NeteaseLyric) -> LyricCandidate {
    LyricCandidate {
        source: source_id(),
        id: item.song_id,
        title: item.title,
        artist: item.artist,
        album: item.album,
        duration_secs: item.duration_secs,
        instrumental: false,
        plain_lyrics: None,
        synced_lyrics: Some(item.lyrics),
    }
}

impl MetadataProvider for NeteaseProvider {
    fn descriptor(&self) -> &SourceDescriptor {
        static DESCRIPTOR: OnceLock<SourceDescriptor> = OnceLock::new();
        DESCRIPTOR.get_or_init(descriptor)
    }

    fn validate(&self, ctx: &ProviderContext, query: &MetadataQuery) -> Result<(), SourceError> {
        if query.title.trim().is_empty() {
            return Err(SourceError::new(
                source_id(),
                SourceErrorKind::InvalidQuery,
            ));
        }
        if ctx.auth.access_token.trim().is_empty() {
            return Err(SourceError::new(
                source_id(),
                SourceErrorKind::LoginRequired,
            ));
        }
        Ok(())
    }

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &MetadataQuery,
        page: &PageRequest,
    ) -> Result<MetadataSearchPage, SourceError> {
        MetadataProvider::validate(self, ctx, query)?;
        let offset = (page.page as u32).saturating_mul(page.page_size);
        let result = netease::search_candidates(
            &ctx.auth.app_id,
            &ctx.auth.private_key,
            &ctx.auth.device_id,
            &ctx.auth.access_token,
            &query.title,
            offset,
            page.page_size,
        )
        .map_err(|err| map_netease_error(&source_id(), err))?;
        let candidates = result
            .candidates
            .into_iter()
            .map(|candidate| MetadataCandidate {
                source: source_id(),
                outcome: candidate.outcome.clone(),
                payload: Arc::new(candidate),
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
        if candidate.source != source_id() {
            return None;
        }
        let payload = candidate.payload.downcast_ref::<NeteaseCandidate>()?;
        netease::fetch_thumbnail(payload)
    }

    fn resolve(
        &self,
        ctx: &ProviderContext,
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
            .downcast_ref::<NeteaseCandidate>()
            .ok_or_else(|| SourceError::new(source_id(), SourceErrorKind::InvalidCandidate))?;
        netease::resolve_candidate(
            &ctx.auth.app_id,
            &ctx.auth.private_key,
            &ctx.auth.device_id,
            &ctx.auth.access_token,
            payload,
        )
        .map_err(|err| map_netease_error(&source_id(), err))
    }
}

impl LyricProvider for NeteaseProvider {
    fn descriptor(&self) -> &SourceDescriptor {
        static DESCRIPTOR: OnceLock<SourceDescriptor> = OnceLock::new();
        DESCRIPTOR.get_or_init(descriptor)
    }

    fn validate(&self, ctx: &ProviderContext, query: &LyricQuery) -> Result<(), SourceError> {
        if query.title.trim().is_empty() {
            return Err(SourceError::new(
                source_id(),
                SourceErrorKind::InvalidQuery,
            ));
        }
        if ctx.auth.access_token.trim().is_empty() {
            return Err(SourceError::new(
                source_id(),
                SourceErrorKind::LoginRequired,
            ));
        }
        Ok(())
    }

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &LyricQuery,
    ) -> Result<Vec<LyricCandidate>, SourceError> {
        LyricProvider::validate(self, ctx, query)?;
        let keyword = if query.artist.trim().is_empty() {
            query.title.trim().to_string()
        } else {
            format!("{} {}", query.title.trim(), query.artist.trim())
        };
        let items = netease::search_lyrics(
            &ctx.auth.app_id,
            &ctx.auth.private_key,
            &ctx.auth.device_id,
            &ctx.auth.access_token,
            &keyword,
            5,
        )
        .map_err(|err| map_netease_error(&source_id(), err))?;
        Ok(items.into_iter().map(netease_lyric_candidate).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(token: &str) -> ProviderContext {
        ProviderContext {
            auth: super::super::provider::AuthSnapshot {
                configured: true,
                app_id: "app".into(),
                private_key: "key".into(),
                device_id: "device".into(),
                access_token: token.into(),
                user_session: !token.is_empty(),
                expires_at_ms: 0,
            },
        }
    }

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
    fn descriptor_capabilities_and_auth() {
        let provider = NeteaseProvider;
        let desc = MetadataProvider::descriptor(&provider);
        assert_eq!(desc.id, SourceId::new("netease"));
        assert_eq!(desc.icon, SourceIcon::Badge("NE"));
        assert!(desc.capabilities.metadata && desc.capabilities.lyrics);
        assert_eq!(desc.auth, Some(AuthKind::QrLogin));
    }

    #[test]
    fn validate_requires_title_and_token() {
        let provider = NeteaseProvider;
        let no_token = ctx("");
        assert_eq!(
            MetadataProvider::validate(
                &provider,
                &no_token,
                &MetadataQuery {
                    title: "Song".into(),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind,
            SourceErrorKind::LoginRequired
        );
        assert_eq!(
            MetadataProvider::validate(
                &provider,
                &ctx("token"),
                &MetadataQuery {
                    title: "".into(),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind,
            SourceErrorKind::InvalidQuery
        );
        assert_eq!(
            LyricProvider::validate(
                &provider,
                &no_token,
                &LyricQuery {
                    title: "Song".into(),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind,
            SourceErrorKind::LoginRequired
        );
        assert_eq!(
            LyricProvider::validate(
                &provider,
                &ctx("token"),
                &LyricQuery {
                    title: "".into(),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind,
            SourceErrorKind::InvalidQuery
        );
    }

    #[test]
    fn maps_netease_errors_without_sensitive_data() {
        let source = source_id();
        assert_eq!(
            map_netease_error(&source, NeteaseError::LoginRequired).kind,
            SourceErrorKind::LoginRequired
        );
        assert_eq!(
            map_netease_error(&source, NeteaseError::NotAuthorized("denied".into())).kind,
            SourceErrorKind::NotAuthorized
        );
        let api = map_netease_error(
            &source,
            NeteaseError::Api {
                code: 1402,
                message: "非法sign参数".into(),
            },
        );
        assert_eq!(api.kind, SourceErrorKind::Other);
        assert!(api.detail.contains("(1402)"));
        assert!(!api.detail.to_lowercase().contains("token"));
        assert_eq!(
            map_netease_error(&source, NeteaseError::InvalidConfig("bad key".into())).kind,
            SourceErrorKind::MissingConfig
        );
        assert_eq!(
            map_netease_error(&source, NeteaseError::Network("net".into())).kind,
            SourceErrorKind::Network
        );
        assert_eq!(
            map_netease_error(&source, NeteaseError::NoMatch("none".into())).kind,
            SourceErrorKind::NoMatch
        );
    }

    #[test]
    fn rejects_wrong_payload_and_converts_lyrics() {
        let provider = NeteaseProvider;
        let context = ctx("token");
        let wrong = candidate_with_payload(Arc::new(()));
        assert_eq!(
            provider.resolve(&context, &wrong).unwrap_err().kind,
            SourceErrorKind::InvalidCandidate
        );
        assert!(provider.thumbnail(&context, &wrong).is_none());

        let lyric = netease_lyric_candidate(NeteaseLyric {
            song_id: "42".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_secs: None,
            lyrics: "[00:00]x".into(),
        });
        assert_eq!(lyric.source, SourceId::new("netease"));
        assert_eq!(lyric.id, "42");
        assert_eq!(lyric.lyrics(), Some("[00:00]x"));
    }
}
