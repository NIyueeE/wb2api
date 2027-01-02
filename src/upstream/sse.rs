//! Reading an upstream Server-Sent Events stream.
//!
//! The upstream always answers `stream=true`, so both the streaming and the
//! non-streaming client paths read the same wire format. This module owns the
//! byte-to-line split and the JSON decode; everything above it works on parsed
//! chunks.

use std::collections::HashMap;
use std::pin::Pin;
use std::task::{Context, Poll};

impl std::fmt::Debug for SseLineStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SseLineStream")
            .field("buffered_bytes", &self.buffer.len())
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

/// A line-oriented reader over a byte stream.
///
/// `reqwest` hands back `Bytes` chunks of arbitrary size; SSE frames are
/// newline-delimited, so a chunk boundary can fall anywhere inside a frame.
/// This reader buffers the remainder and yields whole lines, which is the only
/// shape the parsers above need.
pub struct SseLineStream {
    /// The underlying byte stream.
    inner: Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>,
    /// Bytes read but not yet terminated by a newline.
    buffer: Vec<u8>,
    /// Whether the underlying stream has ended.
    done: bool,
}

impl SseLineStream {
    /// Wraps a byte stream.
    pub fn new<S>(stream: S) -> Self
    where
        S: futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send + 'static,
    {
        Self {
            inner: Box::pin(stream),
            buffer: Vec::new(),
            done: false,
        }
    }
}

impl futures_util::Stream for SseLineStream {
    type Item = Result<String, crate::error::Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            // A complete line is already buffered: hand it out without touching
            // the network again.
            if let Some(position) = this.buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = this.buffer.drain(..=position).collect();
                return Poll::Ready(Some(Ok(decode_line(&line))));
            }
            if this.done {
                if this.buffer.is_empty() {
                    return Poll::Ready(None);
                }
                // The peer closed without a trailing newline; the last frame is
                // still a frame.
                let rest = std::mem::take(&mut this.buffer);
                return Poll::Ready(Some(Ok(decode_line(&rest))));
            }
            match this.inner.as_mut().poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => this.done = true,
                Poll::Ready(Some(Err(err))) => {
                    this.done = true;
                    return Poll::Ready(Some(Err(crate::error::Error::Http(err))));
                }
                Poll::Ready(Some(Ok(chunk))) => this.buffer.extend_from_slice(&chunk),
            }
        }
    }
}

/// Decodes one wire line, dropping the newline and any carriage return.
fn decode_line(line: &[u8]) -> String {
    let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
    let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
    String::from_utf8_lossy(trimmed).into_owned()
}

/// Strips the `data:` prefix of an SSE line.
///
/// Returns an empty string for comments, heartbeats and blank lines, so a
/// caller can skip them with one check.
#[must_use]
pub fn strip_data_prefix(line: &str) -> String {
    let line = line.trim();
    if line.is_empty() || line.starts_with(':') {
        return String::new();
    }
    let mut payload = line;
    while let Some(rest) = payload.strip_prefix("data:") {
        payload = rest.trim();
    }
    if payload.is_empty() || payload.starts_with(':') {
        return String::new();
    }
    payload.to_owned()
}

/// Whether a wire line is the upstream's end-of-stream marker.
#[must_use]
pub fn is_done_line(line: &str) -> bool {
    strip_data_prefix(line) == "[DONE]"
}

/// Whether a non-empty tool-argument string is not valid JSON.
///
/// A stream cut off by `max_tokens` or a dropped connection leaves the last
/// tool call with half-written arguments. An empty/whitespace string is a
/// legal no-argument call, and any parseable JSON (including a scalar or
/// `null`) is the model's own output for the client to validate; only a
/// non-empty unparsable string counts as truncation.
#[must_use]
pub fn is_truncated_arguments(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(trimmed).is_err()
}

/// Removes tool calls whose arguments are half-written JSON.
pub fn drop_truncated_tool_calls(message: &mut serde_json::Map<String, serde_json::Value>) {
    let Some(serde_json::Value::Array(calls)) = message.get_mut("tool_calls") else {
        return;
    };
    calls.retain(|call| {
        !call
            .get("function")
            .and_then(|function| function.get("arguments"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(is_truncated_arguments)
    });
    if calls.is_empty() {
        message.remove("tool_calls");
    }
}

/// One parsed upstream chunk.
///
/// The upstream sends an OpenAI-shaped stream, so the shape is kept as a
/// [`serde_json::Value`] and the readers pull the fields they need. That keeps
/// unknown fields on the wire instead of silently dropping them.
#[derive(Debug, Clone)]
pub struct UpstreamChunk {
    /// The raw JSON object.
    pub value: serde_json::Value,
}

impl UpstreamChunk {
    /// Parses one line, returning `None` for anything that is not an object.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let data = strip_data_prefix(line);
        if data.is_empty() || data == "[DONE]" {
            return None;
        }
        let mut value = serde_json::from_str::<serde_json::Value>(&data).ok()?;
        normalize_reasoning_alias(&mut value);
        value.is_object().then_some(Self { value })
    }

    /// The chunk's id, when it carries one.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.value.get("id").and_then(serde_json::Value::as_str)
    }

    /// The usage block, when the chunk carries one.
    #[must_use]
    pub fn usage(&self) -> Option<&serde_json::Value> {
        self.value.get("usage").filter(|u| u.is_object())
    }

    /// The first choice's delta, when the chunk carries choices.
    #[must_use]
    pub fn delta(&self) -> Option<&serde_json::Value> {
        self.value
            .get("choices")?
            .as_array()?
            .first()?
            .get("delta")
            .filter(|d| d.is_object())
    }

    /// The first choice's finish reason, when it is set and non-empty.
    #[must_use]
    pub fn finish_reason(&self) -> Option<&str> {
        let reason = self
            .value
            .get("choices")?
            .as_array()?
            .first()?
            .get("finish_reason")?;
        if reason.is_string() && reason.as_str() != Some("") {
            reason.as_str()
        } else {
            None
        }
    }

    /// The error this chunk carries, when it is an error event.
    ///
    /// The upstream announces a broken turn inside the stream as
    /// `{"error":{...}}` rather than with an HTTP status. Treating that as an
    /// ordinary choice-less chunk would end the client's stream as if the
    /// answer had completed.
    #[must_use]
    pub fn error_message(&self) -> Option<String> {
        if let Some(error) = self.value.get("error") {
            if error.is_null() {
                return None;
            }
            return Some(
                error
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .map_or_else(|| error.to_string(), str::to_owned),
            );
        }
        // Some upstream failures arrive as HTTP 200 with a business envelope
        // instead of the OpenAI-shaped `error` key. A non-zero top-level code
        // is an error even though the transport succeeded.
        let code = self.value.get("code").and_then(serde_json::Value::as_i64)?;
        if code == 0 {
            return None;
        }
        let message = self
            .value
            .get("msg")
            .or_else(|| self.value.get("message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        Some(if message.is_empty() {
            format!("upstream code {code}")
        } else {
            format!("upstream code {code}: {message}")
        })
    }
}

/// A comparable token total for one usage block.
///
/// The trailing usage frame is normally the largest, but a stream that omits
/// `total_tokens` still carries prompt/completion counts. Falling back to their
/// sum keeps a summary-only frame from looking like zero usage.
#[must_use]
pub fn usage_total(usage: &serde_json::Value) -> i64 {
    if let Some(total) = usage
        .get("total_tokens")
        .and_then(serde_json::Value::as_i64)
    {
        return total;
    }
    let pick = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| usage.get(*key).and_then(serde_json::Value::as_i64))
            .unwrap_or(0)
    };
    pick(&["prompt_tokens", "input_tokens", "input_tokens_total"]).saturating_add(pick(&[
        "completion_tokens",
        "output_tokens",
        "output_tokens_total",
    ]))
}

/// Whether an incoming usage block supersedes the one already held.
#[must_use]
pub(crate) fn supersedes_usage(
    current: Option<&serde_json::Value>,
    incoming: &serde_json::Value,
) -> bool {
    current.is_none_or(|current| usage_total(incoming) >= usage_total(current))
}

/// Renames the upstream's older `reasoning` delta field onto the name the
/// client protocols use.
fn normalize_reasoning_alias(value: &mut serde_json::Value) {
    let Some(choices) = value
        .get_mut("choices")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for choice in choices {
        let Some(delta) = choice
            .get_mut("delta")
            .and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        if !delta.contains_key("reasoning_content")
            && let Some(reasoning) = delta.remove("reasoning")
        {
            delta.insert("reasoning_content".to_owned(), reasoning);
        }
    }
}

/// Normalises the upstream's cumulative reasoning snapshots into deltas.
///
/// `WorkBuddy` sends the whole reasoning prefix it has produced so far rather
/// than just the new fragment. Forwarding that verbatim duplicates the trace in
/// every client protocol, so this keeps the last prefix per choice index and
/// only releases the unseen suffix. Fragments that are not a prefix of the last
/// snapshot are treated as new output (the reference makes the same distinction)
/// so genuine deltas still pass through.
#[derive(Debug, Default)]
pub struct ReasoningNormalizer {
    /// The reasoning text already handed to the client, per choice index.
    sent: HashMap<usize, String>,
}

impl ReasoningNormalizer {
    /// Rewrites one chunk in place.
    pub fn normalize(&mut self, chunk: &mut UpstreamChunk) {
        let Some(choices) = chunk
            .value
            .get_mut("choices")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return;
        };
        for (position, choice) in choices.iter_mut().enumerate() {
            let index = choice
                .get("index")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(position);
            let Some(delta) = choice
                .get_mut("delta")
                .and_then(serde_json::Value::as_object_mut)
            else {
                continue;
            };
            let Some(fragment) = delta
                .get("reasoning_content")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            // Borrow the already-sent prefix instead of cloning it: a long
            // cumulative trace would otherwise copy the whole prefix per chunk.
            let sent = self.sent.get(&index).map_or("", String::as_str);
            let added = if let Some(suffix) = fragment.strip_prefix(sent) {
                suffix.to_owned()
            } else if sent.starts_with(fragment) {
                String::new()
            } else {
                fragment.to_owned()
            };
            if added.is_empty() {
                delta.remove("reasoning_content");
                continue;
            }
            self.sent.entry(index).or_default().push_str(&added);
            delta.insert(
                "reasoning_content".to_owned(),
                serde_json::Value::String(added),
            );
        }
    }
}

/// The largest tool-call slot table a stream may grow to by upstream index.
///
/// An index below the bound addresses its slot directly; an index at or above
/// it is treated like a missing one, so a malformed chunk cannot make a
/// converter allocate a huge table.
pub(crate) const MAX_TOOL_CALL_SLOTS: usize = 128;

/// The upstream index of a tool-call delta, when it is inside the bound.
#[must_use]
pub(crate) fn bounded_tool_index(call: &serde_json::Value) -> Option<usize> {
    call.get("index")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < MAX_TOOL_CALL_SLOTS)
}

/// Where a tool-call delta without a usable index belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FallbackSlot {
    /// Use the existing slot at this position.
    Existing(usize),
    /// Append a new slot at the end.
    Append,
}

/// Resolves a tool-call delta without a usable index onto the slot table.
///
/// Every converter uses this rule so a missing index cannot truncate a call in
/// one stream family while another keeps it: a known call id wins, then a delta
/// that names a new call while the latest slot is already named opens a slot,
/// and anything else continues the latest slot. `slots` is the current table
/// length; `last_named` says whether the latest slot already carries a name.
#[must_use]
pub(crate) fn fallback_tool_slot(
    id_match: Option<usize>,
    id_hint: Option<&str>,
    has_name: bool,
    slots: usize,
    last_named: bool,
) -> FallbackSlot {
    if let Some(position) = id_match {
        return FallbackSlot::Existing(position);
    }
    if slots == 0 {
        return FallbackSlot::Append;
    }
    let opens_new = id_hint.is_some() || (has_name && last_named);
    if opens_new && slots < MAX_TOOL_CALL_SLOTS {
        return FallbackSlot::Append;
    }
    FallbackSlot::Existing(slots - 1)
}

/// Accumulates the deltas of an upstream stream into one completion object.
///
/// The upstream always streams, so the non-streaming client path is a fold over
/// this same wire format. Keeping the fold as a plain struct — rather than inline
/// in an async function — means the parsing rules can be tested without a
/// network or a runtime.
#[derive(Debug, Default)]
pub struct ChunkFolder {
    /// The id of the response, taken from the first chunk that carries one.
    id: String,
    /// The concatenated assistant text.
    content: String,
    /// The concatenated reasoning trace.
    reasoning: String,
    /// The finish reason, defaulting to `stop`.
    finish: String,
    /// The usage block, kept from the frame with the largest total.
    usage: Option<serde_json::Value>,
    /// The tool calls, accumulated per upstream index.
    tool_calls: Vec<serde_json::Value>,
}

impl ChunkFolder {
    /// Feeds one upstream chunk into the fold.
    pub fn feed(&mut self, chunk: &UpstreamChunk) {
        if let Some(chunk_id) = chunk.id()
            && !chunk_id.is_empty()
        {
            chunk_id.clone_into(&mut self.id);
        }
        if let Some(block) = chunk.usage() {
            // The trailing frame carries the largest total, so an in-band block
            // never overwrites a better one.
            if supersedes_usage(self.usage.as_ref(), block) {
                self.usage = Some(block.clone());
            }
        }
        let Some(delta) = chunk.delta() else {
            if let Some(reason) = chunk.finish_reason() {
                reason.clone_into(&mut self.finish);
            }
            return;
        };
        if let Some(piece) = delta.get("content").and_then(serde_json::Value::as_str) {
            self.content.push_str(piece);
        }
        if let Some(piece) = delta
            .get("reasoning_content")
            .and_then(serde_json::Value::as_str)
        {
            self.reasoning.push_str(piece);
        }
        for call in delta
            .get("tool_calls")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let position = self.tool_call_position(call);
            if let Some(call_id) = call.get("id").and_then(serde_json::Value::as_str)
                && !call_id.is_empty()
            {
                self.tool_calls[position]["id"] = serde_json::Value::String(call_id.to_owned());
            }
            if let Some(function) = call.get("function") {
                if let Some(name) = function.get("name").and_then(serde_json::Value::as_str) {
                    append_to(&mut self.tool_calls[position]["function"]["name"], name);
                }
                if let Some(arguments) = function
                    .get("arguments")
                    .and_then(serde_json::Value::as_str)
                {
                    append_to(
                        &mut self.tool_calls[position]["function"]["arguments"],
                        arguments,
                    );
                }
            }
        }
        if let Some(reason) = chunk.finish_reason() {
            reason.clone_into(&mut self.finish);
        }
    }

    /// Picks the slot one tool-call delta belongs to.
    ///
    /// A valid upstream index addresses its slot directly. A missing or absurd
    /// index falls back to the latest slot or to a known call id, so a
    /// continuation delta cannot invent a nameless slot that truncates the
    /// arguments, and a huge index cannot grow the table without bound.
    fn tool_call_position(&mut self, call: &serde_json::Value) -> usize {
        if let Some(index) = bounded_tool_index(call) {
            while self.tool_calls.len() <= index {
                self.tool_calls.push(empty_tool_call(self.tool_calls.len()));
            }
            return index;
        }
        let id_hint = call
            .get("id")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty());
        let id_match = id_hint.and_then(|id| {
            self.tool_calls
                .iter()
                .position(|slot| slot.get("id").and_then(serde_json::Value::as_str) == Some(id))
        });
        let has_name = call
            .get("function")
            .and_then(|function| function.get("name"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|name| !name.is_empty());
        let last_named = self.tool_calls.last().is_some_and(|slot| {
            slot.get("function")
                .and_then(|function| function.get("name"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|name| !name.is_empty())
        });
        match fallback_tool_slot(
            id_match,
            id_hint,
            has_name,
            self.tool_calls.len(),
            last_named,
        ) {
            FallbackSlot::Existing(position) => position,
            FallbackSlot::Append => {
                self.tool_calls.push(empty_tool_call(self.tool_calls.len()));
                self.tool_calls.len() - 1
            }
        }
    }

    /// Builds the folded completion object.
    ///
    /// `model` is the id the client asked for: the upstream may echo an outbound
    /// alias, and that must not replace the logical model in the answer.
    #[must_use]
    pub fn finish(self, model: &str) -> serde_json::Value {
        let mut content = self.content;
        let mut tool_calls = self.tool_calls;
        let mut finish = self.finish;

        // A placeholder with no function name is upstream padding, not a call:
        // forwarding it would leave a strict client waiting for arguments that
        // never arrive.
        tool_calls.retain(|call| {
            call.get("function")
                .and_then(|f| f.get("name"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|name| !name.is_empty())
        });
        if !tool_calls.is_empty() && finish == "stop" {
            "tool_calls".clone_into(&mut finish);
        }
        if tool_calls.is_empty() && finish == "tool_calls" {
            "stop".clone_into(&mut finish);
        }

        let usage = self
            .usage
            .unwrap_or_else(|| estimate_usage(&content, &self.reasoning));
        let mut message = serde_json::json!({
            "role": "assistant",
            "content": content,
        });
        if !self.reasoning.is_empty() {
            message["reasoning_content"] = serde_json::Value::String(self.reasoning);
        }
        if !tool_calls.is_empty() {
            message["tool_calls"] = serde_json::Value::Array(tool_calls);
        }
        let _ = &mut content;
        serde_json::json!({
            "id": if self.id.is_empty() { "chatcmpl-wb".to_owned() } else { self.id },
            "object": "chat.completion",
            "created": now_secs(),
            "model": model,
            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
            "usage": usage,
        })
    }
}

/// A placeholder tool call the fold fills in.
fn empty_tool_call(index: usize) -> serde_json::Value {
    serde_json::json!({
        "id": format!("call_{index}"),
        "type": "function",
        "function": {"name": "", "arguments": ""},
    })
}

/// Appends one delta fragment onto a string field in place.
fn append_to(slot: &mut serde_json::Value, fragment: &str) {
    if fragment.is_empty() {
        return;
    }
    match slot {
        serde_json::Value::String(existing) => existing.push_str(fragment),
        other => *other = serde_json::Value::String(fragment.to_owned()),
    }
}

/// Current Unix time in seconds.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Estimates a usage block when the upstream sent none.
fn estimate_usage(content: &str, reasoning: &str) -> serde_json::Value {
    let completion = estimate_tokens(content) + estimate_tokens(reasoning);
    let prompt = (completion / 2).max(1);
    serde_json::json!({
        "prompt_tokens": prompt,
        "completion_tokens": completion,
        "total_tokens": prompt + completion,
        "completion_tokens_details": {"reasoning_tokens": estimate_tokens(reasoning)},
        "prompt_tokens_details": {"cached_tokens": 0},
    })
}

/// Estimates the token count of one text.
fn estimate_tokens(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    let total = i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
    let cjk = i64::try_from(text.chars().filter(|c| !c.is_ascii()).count()).unwrap_or(i64::MAX);
    let other = total.saturating_sub(cjk);
    // Integer arithmetic rather than a float division: `other * 10 / 36` is
    // `other / 3.6` without a precision or truncation lint.
    let other_tokens = other.saturating_mul(10) / 36;
    cjk + other_tokens.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_prefixes_are_stripped_once() {
        assert_eq!(strip_data_prefix("data: {\"a\":1}"), "{\"a\":1}");
        assert_eq!(strip_data_prefix("data:data: x"), "x");
        assert_eq!(strip_data_prefix("  data:   spaced  "), "spaced");
    }

    #[test]
    fn comments_and_blanks_are_empty() {
        assert_eq!(strip_data_prefix(""), "");
        assert_eq!(strip_data_prefix(": keepalive"), "");
        assert_eq!(strip_data_prefix("   "), "");
        assert_eq!(strip_data_prefix("event: message"), "event: message");
    }

    #[test]
    fn done_is_not_a_chunk() {
        assert!(UpstreamChunk::parse("data: [DONE]").is_none());
        assert!(UpstreamChunk::parse(": ping").is_none());
        assert!(UpstreamChunk::parse("data: not json").is_none());
    }

    #[test]
    fn a_chunk_exposes_its_fields() {
        let line = "data: {\"id\":\"c1\",\"usage\":{\"total_tokens\":9},\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}";
        let chunk = UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
        assert_eq!(chunk.id(), Some("c1"));
        assert_eq!(
            chunk
                .usage()
                .and_then(|u| u.get("total_tokens"))
                .and_then(serde_json::Value::as_i64),
            Some(9)
        );
        assert_eq!(
            chunk
                .delta()
                .and_then(|d| d.get("content"))
                .and_then(serde_json::Value::as_str),
            Some("hi")
        );
        assert_eq!(chunk.finish_reason(), None);
    }

    #[test]
    fn an_empty_finish_reason_reads_as_absent() {
        let line = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"\"}]}";
        let chunk = UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
        assert_eq!(chunk.finish_reason(), None);
    }

    #[test]
    fn a_reasoning_alias_is_renamed_to_reasoning_content() {
        let line = "data: {\"choices\":[{\"delta\":{\"reasoning\":\"think\"}}]}";
        let chunk = UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
        let delta = chunk.delta().unwrap_or_else(|| panic!("a delta"));
        assert_eq!(
            delta
                .get("reasoning_content")
                .and_then(serde_json::Value::as_str),
            Some("think")
        );
        assert!(delta.get("reasoning").is_none());
    }

    #[test]
    fn an_in_stream_error_event_is_exposed() {
        let line = "data: {\"error\":{\"message\":\"quota exhausted\"}}";
        let chunk = UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
        assert_eq!(chunk.error_message().as_deref(), Some("quota exhausted"));
        let ordinary = UpstreamChunk::parse("data: {\"choices\":[]}")
            .unwrap_or_else(|| panic!("a valid chunk"));
        assert_eq!(ordinary.error_message(), None);
    }

    #[test]
    fn a_nonzero_business_code_is_an_error_even_without_an_error_key() {
        let line = "data: {\"code\":6004,\"msg\":\"超出频率限制\"}";
        let chunk = UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
        assert!(
            chunk
                .error_message()
                .is_some_and(|message| message.contains("6004") && message.contains("超出频率限制"))
        );
        let success = UpstreamChunk::parse("data: {\"code\":0,\"msg\":\"ok\",\"choices\":[]}")
            .unwrap_or_else(|| panic!("a valid chunk"));
        assert_eq!(success.error_message(), None);
    }

    #[test]
    fn cumulative_reasoning_snapshots_become_deltas_per_choice() {
        let mut normalizer = ReasoningNormalizer::default();
        let mut fragments = Vec::new();
        for snapshot in ["想", "想一想", "想", "继续"] {
            let line = format!(
                "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"reasoning_content\":\"{snapshot}\"}}}}]}}"
            );
            let mut chunk =
                UpstreamChunk::parse(&line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
            normalizer.normalize(&mut chunk);
            if let Some(fragment) = chunk
                .delta()
                .and_then(|delta| delta.get("reasoning_content"))
                .and_then(serde_json::Value::as_str)
            {
                fragments.push(fragment.to_owned());
            }
        }
        assert_eq!(fragments, vec!["想", "一想", "继续"]);

        let mut other = UpstreamChunk::parse(
            "data: {\"choices\":[{\"index\":1,\"delta\":{\"reasoning_content\":\"乙\"}}]}",
        )
        .unwrap_or_else(|| panic!("a valid chunk"));
        normalizer.normalize(&mut other);
        assert_eq!(
            other
                .delta()
                .and_then(|delta| delta.get("reasoning_content"))
                .and_then(serde_json::Value::as_str),
            Some("乙")
        );
    }

    #[test]
    fn lines_split_across_chunk_boundaries() {
        let chunks = vec![
            Ok(bytes::Bytes::from_static(b"data: {\"a\"")),
            Ok(bytes::Bytes::from_static(b":1}\n\ndata: [D")),
            Ok(bytes::Bytes::from_static(b"ONE]\n")),
        ];
        let stream = futures_util::stream::iter(chunks);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap_or_else(|err| panic!("runtime: {err}"));
        let lines: Vec<String> = runtime.block_on(async {
            futures_util::StreamExt::collect::<Vec<_>>(SseLineStream::new(stream))
                .await
                .into_iter()
                .filter_map(Result::ok)
                .collect()
        });
        assert_eq!(
            lines,
            vec![
                "data: {\"a\":1}".to_owned(),
                String::new(),
                "data: [DONE]".to_owned()
            ]
        );
    }

    #[test]
    fn a_trailing_line_without_a_newline_is_still_yielded() {
        let chunks = vec![Ok(bytes::Bytes::from_static(b"data: tail"))];
        let stream = futures_util::stream::iter(chunks);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap_or_else(|err| panic!("runtime: {err}"));
        let lines: Vec<String> = runtime.block_on(async {
            futures_util::StreamExt::collect::<Vec<_>>(SseLineStream::new(stream))
                .await
                .into_iter()
                .filter_map(Result::ok)
                .collect()
        });
        assert_eq!(lines, vec!["data: tail".to_owned()]);
    }

    #[test]
    fn a_tool_call_continuation_without_an_index_keeps_its_slot() {
        let mut folder = ChunkFolder::default();
        for line in [
            r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"f","arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"1}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ] {
            let chunk =
                UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
            folder.feed(&chunk);
        }
        let completion = folder.finish("m");
        let calls = completion["choices"][0]["message"]["tool_calls"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(calls.len(), 1, "{completion}");
        assert_eq!(calls[0]["function"]["name"], "f");
        assert_eq!(calls[0]["function"]["arguments"], "{\"a\":1}");
    }

    #[test]
    fn arguments_before_a_name_without_an_index_land_in_one_slot() {
        let mut folder = ChunkFolder::default();
        for line in [
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"f","arguments":"1}"}}]}}]}"#,
        ] {
            let chunk =
                UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
            folder.feed(&chunk);
        }
        let completion = folder.finish("m");
        let calls = completion["choices"][0]["message"]["tool_calls"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(calls.len(), 1, "{completion}");
        assert_eq!(calls[0]["function"]["name"], "f");
        assert_eq!(calls[0]["function"]["arguments"], "{\"a\":1}");
    }

    #[test]
    fn an_absurd_tool_index_does_not_grow_the_slot_table() {
        let mut folder = ChunkFolder::default();
        let line = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":18446744073709551615,"id":"c1","function":{"name":"f","arguments":"{}"}}]}}]}"#;
        let chunk = UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"));
        folder.feed(&chunk);
        assert_eq!(folder.tool_calls.len(), 1);
        let completion = folder.finish("m");
        let calls = completion["choices"][0]["message"]["tool_calls"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(calls.len(), 1, "{completion}");
        assert_eq!(calls[0]["function"]["arguments"], "{}");
    }
}
