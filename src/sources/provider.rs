//! Provider traits and the per-request context passed to them.

use super::{
    LyricCandidate, LyricQuery, MetadataCandidate, MetadataQuery, MetadataSearchPage, PageRequest,
    LookupOutcome, SourceDescriptor, SourceError,
};

/// Pure-data snapshot of a source's authentication state.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AuthSnapshot {
    pub configured: bool,
    pub app_id: String,
    pub private_key: String,
    pub device_id: String,
    pub access_token: String,
    pub user_session: bool,
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for AuthSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthSnapshot")
            .field("configured", &self.configured)
            .field("app_id", &self.app_id)
            .field("private_key", &"<redacted>")
            .field("device_id", &self.device_id)
            .field("access_token", &"<redacted>")
            .field("user_session", &self.user_session)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProviderContext {
    pub auth: AuthSnapshot,
}

pub trait MetadataProvider: Send + Sync {
    #[allow(dead_code)]
    fn descriptor(&self) -> &SourceDescriptor;

    fn validate(&self, ctx: &ProviderContext, query: &MetadataQuery) -> Result<(), SourceError>;

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &MetadataQuery,
        page: &PageRequest,
    ) -> Result<MetadataSearchPage, SourceError>;

    fn thumbnail(
        &self,
        ctx: &ProviderContext,
        candidate: &MetadataCandidate,
    ) -> Option<Vec<u8>>;

    fn resolve(
        &self,
        ctx: &ProviderContext,
        candidate: &MetadataCandidate,
    ) -> Result<LookupOutcome, SourceError>;
}

pub trait LyricProvider: Send + Sync {
    #[allow(dead_code)]
    fn descriptor(&self) -> &SourceDescriptor;

    fn validate(&self, ctx: &ProviderContext, query: &LyricQuery) -> Result<(), SourceError>;

    fn search(
        &self,
        ctx: &ProviderContext,
        query: &LyricQuery,
    ) -> Result<Vec<LyricCandidate>, SourceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_snapshot_debug_redacts_secrets() {
        let snapshot = AuthSnapshot {
            configured: true,
            app_id: "app".into(),
            private_key: "super-secret-key".into(),
            device_id: "device".into(),
            access_token: "super-secret-token".into(),
            user_session: true,
            expires_at_ms: 10,
        };
        let debug = format!("{snapshot:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("super-secret-key"));
        assert!(!debug.contains("super-secret-token"));
    }
}
