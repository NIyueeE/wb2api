//! The upstream chat channel.
//!
//! [`ChatChannel`] is the seam between the API layer and a vendor: the endpoints
//! never name a concrete exit, so a second vendor is a new implementation rather
//! than a change to every route. [`WorkBuddyChannel`] is the `WorkBuddy` one.

pub mod body;
pub mod open;
pub mod sse;

pub use body::build_upstream_body;
pub use open::ChannelFuture;
pub use open::{ChatChannel, ChatRequest, ChatStream, FailingChannel, WorkBuddyChannel};
pub use sse::{ChunkFolder, SseLineStream, UpstreamChunk};
