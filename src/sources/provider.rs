//! Provider traits and the per-request context passed to them.

use super::{
    LyricCandidate, LyricQuery, MetadataCandidate, MetadataQuery, MetadataSearchPage, PageRequest,
    LookupOutcome, SourceDescriptor, SourceError,
};

/// Pure-data snapshot of a source's authentication state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthSnapshot {
    pub configured: bool,
    pub app_id: String,
    pub private_key: String,
    pub device_id: String,
    pub access_token: String,
    pub user_session: bool,
    pub expires_at_ms: u64,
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
