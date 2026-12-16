//! The upstream chat channel.
//!
//! [`ChatChannel`] is the seam between the API layer and a chat source: the
//! endpoints never name a concrete channel, so tests and replacement channels
//! can implement it without changing every route. [`WorkBuddyChannel`] is the
//! shipped `WorkBuddy` implementation.

pub mod body;
pub mod open;
mod sanitize;
pub mod sse;

pub use body::build_upstream_body;
pub use open::ChannelFuture;
pub use open::{ChatChannel, ChatRequest, ChatStream, FailingChannel, WorkBuddyChannel};
pub use sse::{ChunkFolder, SseLineStream, UpstreamChunk};
