//! Synchronization with the forges: decides which sources to poll, calls the
//! forge, and hands new release lists to a `ReleaseSink`.

mod poller;

pub use poller::{PollOutcome, PollSummary, Poller, ReleaseSink};
