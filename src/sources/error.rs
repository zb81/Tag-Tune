//! Normalized errors returned by query providers.

use super::SourceId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceErrorKind {
    MissingConfig,
    LoginRequired,
    NotAuthorized,
    RateLimited,
    Http(u16),
    Network,
    InvalidResponse,
    NoMatch,
    InvalidQuery,
    InvalidCandidate,
    Unsupported,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceError {
    pub source: SourceId,
    pub kind: SourceErrorKind,
    pub detail: String,
}

impl SourceError {
    pub fn new(source: SourceId, kind: SourceErrorKind) -> Self {
        Self {
            source,
            kind,
            detail: String::new(),
        }
    }

    pub fn with_detail(source: SourceId, kind: SourceErrorKind, detail: impl Into<String>) -> Self {
        Self {
            source,
            kind,
            detail: detail.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_error_keeps_source_kind_and_detail() {
        let err = SourceError::with_detail(
            SourceId::new("netease"),
            SourceErrorKind::Http(500),
            "server error",
        );
        assert_eq!(err.source, SourceId::new("netease"));
        assert_eq!(err.kind, SourceErrorKind::Http(500));
        assert_eq!(err.detail, "server error");
        assert!(
            SourceError::new(SourceId::new("lrclib"), SourceErrorKind::Network)
                .detail
                .is_empty()
        );
    }
}
