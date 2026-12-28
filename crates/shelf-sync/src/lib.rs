//! Synchronization with the forges: decides which sources to poll, calls the
//! forge, and hands new release lists to a `ReleaseSink`; then indexes the
//! headers of their packages.

mod builder;
mod events;
mod indexer;
mod poller;
mod publisher;
mod sink;

pub use builder::{
    BUILD_RETRY, BUILD_TIMEOUT, BUILT_FORMATS, BuildRepository, BuildState, BuildStatus,
    BuildSummary, Builder, BuiltStore, MAX_BUILDS_PER_ROUND, MAX_INPUT_SIZE, PruneBuilt,
    SkipReason,
};
pub use events::EventBus;
pub use indexer::{DEFAULT_BATCH, DEFAULT_CONCURRENCY, IndexSummary, Indexer};
pub use poller::{MAX_PAUSE, PollOutcome, PollSummary, Poller, ReleaseSink};
pub use publisher::{
    ChannelOutcome, Duplicate, GENERATOR_VERSION, PublishError, PublishOutcome, PublishRepository,
    Publisher, duplicates,
};
pub use sink::{DbReleaseSink, release_data};
