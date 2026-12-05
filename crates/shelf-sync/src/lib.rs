//! Synchronization with the forges: decides which sources to poll, calls the
//! forge, and hands new release lists to a `ReleaseSink`.

mod events;
mod poller;
mod sink;

pub use events::EventBus;
pub use poller::{PollOutcome, PollSummary, Poller, ReleaseSink};
pub use sink::{DbReleaseSink, release_data};
