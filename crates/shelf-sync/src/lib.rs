//! Synchronization with the forges: decides which sources to poll, calls the
//! forge, and hands new release lists to a `ReleaseSink`; then indexes the
//! headers of their packages.

mod events;
mod indexer;
mod poller;
mod sink;

pub use events::EventBus;
pub use indexer::{DEFAULT_BATCH, DEFAULT_CONCURRENCY, IndexSummary, Indexer};
pub use poller::{PollOutcome, PollSummary, Poller, ReleaseSink};
pub use sink::{DbReleaseSink, release_data};
