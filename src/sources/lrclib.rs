//! LRCLIB lyrics provider adapter.

use super::provider::{LyricProvider, ProviderContext};
use super::{
    LyricCandidate, LyricQuery, SourceCapabilities, SourceDescriptor, SourceError,
    SourceErrorKind, SourceIcon, SourceId,
};
use crate::lrclib::{LrclibError, USER_AGENT};

pub struct LrclibProvider;

fn source_id() -> SourceId {
    SourceId::new("lrclib")
}

pub fn descriptor() -> SourceDescriptor {
    SourceDescriptor {
        id: source_id(),
        icon: SourceIcon::Badge("LRC"),
        order: 0,
        capabilities: SourceCapabilities {
            lyrics: true,
            lyrics_download: true,
            ..Default::default()
        },
        auth: None,
    }
}

pub fn map_lrclib_error(source: &SourceId, err: LrclibError) -> SourceError {
    match err {
        LrclibError::EmptyQuery => SourceError::new(source.clone(), SourceErrorKind::InvalidQuery),
        LrclibError::Http(code) => SourceError::new(source.clone(), SourceErrorKind::Http(code)),
        LrclibError::Network(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::Network, detail)
        }
        LrclibError::InvalidResponse(detail) => {
            SourceError::with_detail(source.clone(), SourceErrorKind::InvalidResponse, detail)
        }
    }
}

impl LyricProvider for LrclibProvider {
    fn descriptor(&self) -> &SourceDescriptor {
        // Return a reference to a static descriptor via OnceLock.
        static DESCRIPTOR: std::sync::OnceLock<SourceDescriptor> = std::sync::OnceLock::new();
        DESCRIPTOR.get_or_init(descriptor)
    }

    fn validate(&self, _ctx: &ProviderContext, query: &LyricQuery) -> Result<(), SourceError> {
        if query.title.trim().is_empty() {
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
        _ctx: &ProviderContext,
        query: &LyricQuery,
    ) -> Result<Vec<LyricCandidate>, SourceError> {
        self.validate(_ctx, query)?;
        crate::lrclib::search(&query.title, &query.artist, &query.album)
            .map_err(|err| map_lrclib_error(&source_id(), err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrclib_descriptor_and_validation() {
        let provider = LrclibProvider;
        let desc = provider.descriptor();
        assert_eq!(desc.id, SourceId::new("lrclib"));
        assert_eq!(desc.icon, SourceIcon::Badge("LRC"));
        assert!(desc.capabilities.lyrics && desc.capabilities.lyrics_download);
        assert!(!desc.capabilities.metadata);
        assert!(desc.auth.is_none());
        let ctx = ProviderContext::default();
        assert_eq!(
            provider
                .validate(
                    &ctx,
                    &LyricQuery {
                        title: "  ".into(),
                        ..Default::default()
                    }
                )
                .unwrap_err()
                .kind,
            SourceErrorKind::InvalidQuery
        );
        assert!(
            provider
                .validate(
                    &ctx,
                    &LyricQuery {
                        title: "Song".into(),
                        ..Default::default()
                    }
                )
                .is_ok()
        );
    }

    #[test]
    fn maps_lrclib_errors() {
        let source = SourceId::new("lrclib");
        assert_eq!(
            map_lrclib_error(&source, LrclibError::EmptyQuery).kind,
            SourceErrorKind::InvalidQuery
        );
        assert_eq!(
            map_lrclib_error(&source, LrclibError::Http(500)).kind,
            SourceErrorKind::Http(500)
        );
        let net = map_lrclib_error(&source, LrclibError::Network("x".into()));
        assert_eq!(net.kind, SourceErrorKind::Network);
        assert_eq!(net.detail, "x");
        let invalid = map_lrclib_error(&source, LrclibError::InvalidResponse("bad".into()));
        assert_eq!(invalid.kind, SourceErrorKind::InvalidResponse);
        let _ = USER_AGENT;
    }
}
