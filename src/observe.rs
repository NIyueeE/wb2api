//! The log, readable over HTTP.
//!
//! A gateway that runs unattended produces its own record of what it did: which
//! account was leased, why a request failed, how much welfare landed. That
//! record used to exist only in the process's stdout, which meant answering
//! "what happened while I was away" required shell access to the host. This
//! module keeps a bounded tail of the same events and serves it, so a control
//! panel — or `curl` from a phone — can read it.
//!
//! The ring is fed by a [`tracing`] layer rather than by call sites that log
//! twice: there is exactly one log, and `RUST_LOG` decides what lands in it
//! just as it decides what reaches the terminal. Nothing is captured that the
//! operator has not already chosen to see.
//!
//! The gateway never logs a credential — tokens live in [`crate::account`]
//! fields that no log statement names — so the tail is safe to hand to a
//! browser once the caller is authenticated.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;

/// How many lines the ring keeps.
///
/// A panel polls this, and a line costs a few hundred bytes: 500 lines is a few
// seconds of a chatty gateway and a few minutes of an idle one — enough to see
/// what just happened without holding the process's memory hostage.
const CAPACITY: usize = 500;

/// How many live tails one gateway serves at once.
///
/// A tail that falls behind loses the lines it missed rather than slowing the
/// request path down, so the bound only decides how many slow readers exist.
const TAILS: usize = 16;

/// One captured log line.
#[derive(Debug, Clone)]
pub struct LogLine {
    /// The position in the ring; a reader asks for everything after its own.
    pub seq: u64,
    /// When the line was captured, in epoch milliseconds.
    pub at: i64,
    /// The level, as `tracing` spells it.
    pub level: String,
    /// The module that emitted the line.
    pub target: String,
    /// The message and its fields, already rendered.
    pub message: String,
}

impl LogLine {
    /// The line as the terminal shows it, for a tail that wants to be read
    /// rather than parsed.
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "{} {:>5} {}: {}",
            iso(self.at),
            self.level,
            self.target,
            self.message
        )
    }

    /// The line as JSON, for a panel that renders its own columns.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "seq": self.seq,
            "at": self.at,
            "iso": iso(self.at),
            "level": self.level,
            "target": self.target,
            "message": self.message,
        })
    }
}

/// A bounded tail of the log, with a live channel on top.
#[derive(Debug, Clone)]
pub struct LogRing {
    /// The kept lines and the counter they are numbered by.
    inner: Arc<Mutex<Inner>>,
    /// The live tails.
    sender: broadcast::Sender<LogLine>,
}

/// The guarded half of a [`LogRing`].
#[derive(Debug, Default)]
struct Inner {
    /// The last sequence number handed out.
    seq: u64,
    /// The kept lines, oldest first.
    lines: VecDeque<LogLine>,
}

impl LogRing {
    /// Builds an empty ring.
    #[must_use]
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(TAILS);
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
            sender,
        }
    }

    /// Appends one line and hands it to every live tail.
    ///
    /// A poisoned lock is recovered rather than propagated: a panic inside a
    /// log statement must not take the log down with it, and the next line
    /// simply overwrites whatever was half-written.
    pub fn push(&self, level: String, target: String, message: String) {
        let line = {
            let mut inner = self.lock();
            inner.seq += 1;
            let line = LogLine {
                seq: inner.seq,
                at: now_millis(),
                level,
                target,
                message,
            };
            inner.lines.push_back(line.clone());
            while inner.lines.len() > CAPACITY {
                inner.lines.pop_front();
            }
            line
        };
        // A ring with no tail is the normal case; the send fails only when
        // nobody is listening, which is not an error worth logging.
        let _ = self.sender.send(line);
    }

    /// The lines after `after`, oldest first, at most `limit` of them.
    #[must_use]
    pub fn since(&self, after: u64, limit: usize) -> Vec<LogLine> {
        let inner = self.lock();
        inner
            .lines
            .iter()
            .filter(|line| line.seq > after)
            .take(limit)
            .cloned()
            .collect()
    }

    /// A page of lines after `after`, together with the sequence to resume at.
    ///
    /// Both come from one lock acquisition: deriving the resume point with a
    /// separate `latest()` call would skip lines pushed between the two reads,
    /// and a truncated page would skip everything past `limit`.
    #[must_use]
    pub fn since_page(&self, after: u64, limit: usize) -> (Vec<LogLine>, u64) {
        let inner = self.lock();
        let lines: Vec<LogLine> = inner
            .lines
            .iter()
            .filter(|line| line.seq > after)
            .take(limit)
            .cloned()
            .collect();
        let seq = lines.last().map_or(inner.seq, |line| line.seq);
        (lines, seq)
    }

    /// The newest sequence number, which is where a reader resumes from.
    #[must_use]
    pub fn latest(&self) -> u64 {
        self.lock().seq
    }

    /// A receiver for the lines pushed from now on.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<LogLine> {
        self.sender.subscribe()
    }

    /// Locks the inner state, recovering from a poisoned lock.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for LogRing {
    fn default() -> Self {
        Self::new()
    }
}

/// The tracing layer that copies every event into a ring.
#[derive(Debug, Clone)]
pub struct RingLayer {
    /// The ring to feed.
    ring: LogRing,
}

impl RingLayer {
    /// Builds a layer over one ring.
    #[must_use]
    pub fn new(ring: LogRing) -> Self {
        Self { ring }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for RingLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut collector = Collector::default();
        event.record(&mut collector);
        let metadata = event.metadata();
        self.ring.push(
            metadata.level().to_string(),
            metadata.target().to_owned(),
            collector.render(),
        );
    }
}

/// Collects the message and the fields of one event.
#[derive(Debug, Default)]
struct Collector {
    /// The event's message.
    message: String,
    /// The fields that are not the message, in the order they were recorded.
    fields: Vec<(String, String)>,
}

impl Collector {
    /// The line as the terminal would show it.
    fn render(&self) -> String {
        if self.fields.is_empty() {
            return self.message.clone();
        }
        let fields = self
            .fields
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("{} {fields}", self.message)
    }
}

impl tracing::field::Visit for Collector {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        if field.name() == "message" {
            self.message = unquote(text);
        } else {
            self.fields.push((field.name().to_owned(), text));
        }
    }
}

/// Strips the quotes a `Debug` string carries.
///
/// `format_args!` renders without them, so this only fires for a value that was
/// recorded as a plain string — and stripping a pair that is not there would be
/// a silent lie, so both ends have to match.
fn unquote(text: String) -> String {
    match text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(inner) => inner.to_owned(),
        None => text,
    }
}

/// The current time in epoch milliseconds.
fn now_millis() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |span| span.as_millis()),
    )
    .unwrap_or(i64::MAX)
}

/// A timestamp as a Beijing wall-clock string.
fn iso(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis).map_or_else(
        || millis.to_string(),
        |at| {
            crate::clock::from_utc(at)
                .format("%H:%M:%S%.3f")
                .to_string()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> LogRing {
        LogRing::new()
    }

    #[test]
    fn a_line_is_numbered_and_kept() {
        let ring = ring();
        ring.push("INFO".to_owned(), "test".to_owned(), "first".to_owned());
        ring.push("INFO".to_owned(), "test".to_owned(), "second".to_owned());
        assert_eq!(ring.latest(), 2);
        let lines = ring.since(0, 10);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].message, "first");
        assert_eq!(lines[1].seq, 2);
    }

    #[test]
    fn a_reader_resumes_after_its_own_position() {
        let ring = ring();
        ring.push("INFO".to_owned(), "test".to_owned(), "one".to_owned());
        let after = ring.latest();
        ring.push("INFO".to_owned(), "test".to_owned(), "two".to_owned());
        let lines = ring.since(after, 10);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].message, "two");
    }

    #[test]
    fn a_truncated_page_resumes_at_the_last_line_it_returned() {
        let ring = ring();
        for message in ["one", "two", "three"] {
            ring.push("INFO".to_owned(), "test".to_owned(), message.to_owned());
        }
        let (first, seq) = ring.since_page(0, 2);
        assert_eq!(first.len(), 2);
        assert_eq!(seq, 2);
        let (second, seq) = ring.since_page(seq, 2);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].message, "three");
        assert_eq!(seq, 3);
        let (empty, seq) = ring.since_page(seq, 2);
        assert!(empty.is_empty());
        assert_eq!(seq, 3);
    }

    #[test]
    fn the_ring_keeps_only_what_it_holds() {
        let ring = ring();
        for index in 0..(CAPACITY + 5) {
            ring.push(
                "INFO".to_owned(),
                "test".to_owned(),
                format!("line {index}"),
            );
        }
        let lines = ring.since(0, 1000);
        assert_eq!(lines.len(), CAPACITY);
        assert_eq!(lines[0].message, format!("line {}", 5));
    }

    #[test]
    fn a_tail_sees_what_is_pushed_after_it_subscribes() {
        let ring = ring();
        let mut tail = ring.subscribe();
        ring.push("WARN".to_owned(), "test".to_owned(), "live".to_owned());
        let Ok(line) = tail.try_recv() else {
            panic!("a live line was not delivered");
        };
        assert_eq!(line.message, "live");
        assert_eq!(line.level, "WARN");
    }

    #[test]
    fn a_message_and_its_fields_render_together() {
        let collector = Collector {
            message: "the pool is empty".to_owned(),
            fields: vec![("reason".to_owned(), "\"no account\"".to_owned())],
        };
        assert_eq!(
            collector.render(),
            "the pool is empty reason=\"no account\""
        );
    }

    #[test]
    fn a_quoted_message_loses_its_quotes() {
        assert_eq!(unquote("\"plain\"".to_owned()), "plain");
        // A string that only opens a quote is not a quoted string.
        assert_eq!(unquote("\"half".to_owned()), "\"half");
    }

    #[test]
    fn a_rendered_line_carries_the_level_and_the_target() {
        let line = LogLine {
            seq: 1,
            at: 0,
            level: "INFO".to_owned(),
            target: "wb2api::test".to_owned(),
            message: "hello".to_owned(),
        };
        assert!(line.render().contains("INFO"));
        assert!(line.render().contains("wb2api::test: hello"));
    }

    #[test]
    fn the_json_shape_names_every_column() {
        let line = LogLine {
            seq: 7,
            at: 1_700_000_000_000,
            level: "ERROR".to_owned(),
            target: "t".to_owned(),
            message: "m".to_owned(),
        };
        let json = line.to_json();
        assert_eq!(json["seq"], 7);
        assert_eq!(json["level"], "ERROR");
        assert!(json["iso"].is_string());
    }
}
