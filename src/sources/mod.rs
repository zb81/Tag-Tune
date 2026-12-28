//! Query source models, provider traits, registry and adapters.

pub mod error;
pub mod lrclib;
pub mod model;
pub mod musicbrainz;
pub mod netease;
pub mod provider;
pub mod registry;

pub use error::{SourceError, SourceErrorKind};
pub use model::{
    AuthKind, LookupOutcome, LyricCandidate, LyricQuery, MetadataCandidate, MetadataQuery,
    MetadataSearchPage, PageRequest, SourceCapabilities, SourceDescriptor, SourceIcon, SourceId,
};
pub use provider::{AuthSnapshot, LyricProvider, MetadataProvider, ProviderContext};
pub use registry::{SourceEntry, SourceRegistry};
