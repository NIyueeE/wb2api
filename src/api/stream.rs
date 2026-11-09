//! Turning an upstream Chat Completions stream into client-facing SSE frames.
//!
//! Both converters are plain state machines with a `feed` / `finish` pair, so a
//! frame sequence can be asserted without a network or a runtime. The upstream
//! shape and the client shape differ enough that keeping the two conversions
//! side by side is the clearest way to see they agree.

use serde_json::{Map, Value};

use crate::upstream::sse::UpstreamChunk;

/// One client-facing SSE frame.
///
/// The `data` payload is kept separate from the optional event name so the
/// transport layer owns the wire format: a frame that already carried its own
/// `data:` prefix would be double-wrapped on the way out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The event name; `None` for the `OpenAI` protocol, which has no events.
    pub event: Option<String>,
    /// The JSON payload.
    pub data: String,
}

impl Frame {
    /// Builds a data-only frame.
    fn data(payload: String) -> Self {
        Self {
            event: None,
            data: payload,
        }
    }

    /// Builds a named-event frame.
    fn event(name: &str, payload: &Value) -> Self {
        Self {
            event: Some(name.to_owned()),
            data: serde_json::to_string(&payload).unwrap_or_default(),
        }
    }
}

/// The state machine behind an `OpenAI` streaming response.
///
/// The upstream already speaks Chat Completions, so this mostly normalises: one
/// id for the whole reply, the client's logical model instead of the upstream's
/// outbound alias, usage hoisted onto a trailing choices-less frame, and the
/// empty padding fields the upstream adds stripped out.
#[derive(Debug, Default)]
pub struct ChatStreamConverter {
    /// The id every frame of this reply carries.
    chunk_id: String,
    /// The model id the client asked for.
    model: String,
    /// Whether any frame has been emitted yet.
    started: bool,
    /// The last usage block seen.
    usage: Option<Value>,
    /// The finish reason held back until the text has been flushed.
    pending_finish: Option<String>,
}

impl ChatStreamConverter {
    /// Builds a converter for one reply.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            chunk_id: format!("chatcmpl-wb-{}", uuid::Uuid::new_v4().simple()),
            model: model.to_owned(),
            started: false,
            usage: None,
            pending_finish: None,
        }
    }

    /// Feeds one upstream chunk, returning the frames to write.
    pub fn feed(&mut self, chunk: &UpstreamChunk) -> Vec<Frame> {
        let mut frames = Vec::new();
        if !self.started {
            self.started = true;
        }
        if let Some(usage) = chunk.usage() {
            // Usage belongs on a trailing choices-less frame, not on a chunk that
            // also carries choices: strict clients reject the in-band block and
            // then never see the billable numbers.
            let incoming = usage
                .get("total_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let current = self
                .usage
                .as_ref()
                .and_then(|u| u.get("total_tokens").and_then(Value::as_i64))
                .unwrap_or(0);
            if incoming >= current {
                self.usage = Some(usage.clone());
            }
        }
        if let Some(delta) = chunk.delta() {
            let delta = clean_delta(delta);
            if !is_empty_object(&delta) {
                frames.push(self.frame(Some(&delta), None));
            }
        }
        if let Some(reason) = chunk.finish_reason() {
            self.pending_finish = Some(reason.to_owned());
        }
        frames
    }

    /// Emits the terminal frames once the upstream stream ends.
    pub fn finish(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        if !self.started {
            self.started = true;
        }
        if let Some(reason) = self.pending_finish.take() {
            frames.push(self.frame(None, Some(&reason)));
        }
        if let Some(usage) = self.usage.take() {
            frames.push(usage_frame(&self.chunk_id, &self.model, &usage));
        }
        frames
    }

    /// Builds one `chat.completion.chunk` frame.
    fn frame(&self, delta: Option<&Value>, finish_reason: Option<&str>) -> Frame {
        let choices = if delta.is_some() || finish_reason.is_some() {
            Value::Array(vec![serde_json::json!({
                "index": 0,
                "delta": delta.unwrap_or(&Value::Object(Map::new())),
                "finish_reason": finish_reason,
            })])
        } else {
            Value::Array(vec![])
        };
        let object = serde_json::json!({
            "id": self.chunk_id,
            "object": "chat.completion.chunk",
            "created": now_secs(),
            "model": self.model,
            "choices": choices,
        });
        Frame::data(serde_json::to_string(&object).unwrap_or_default())
    }
}

/// The state machine behind an Anthropic Messages streaming response.
///
/// The frame sequence is fixed by the Messages protocol: one `message_start`,
/// then content blocks with their deltas, then `message_delta` and
/// `message_stop`. Upstream reasoning becomes a native `thinking` block so
/// clients such as Claude Code can render it.
#[derive(Debug)]
pub struct AnthropicStreamConverter {
    /// The id of the message being built.
    id: String,
    /// The model id the client asked for.
    model: String,
    /// Whether `message_start` has been emitted.
    started: bool,
    /// The next content-block index to hand out.
    next_index: usize,
    /// The index of the open thinking block, if any.
    thinking_index: Option<usize>,
    /// The index of the open text block, if any.
    text_index: Option<usize>,
    /// The tool calls in flight, keyed by upstream index.
    tools: Vec<ToolSlot>,
    /// The usage block, carried onto `message_delta`.
    usage: Option<Value>,
}

/// One tool call being assembled.
#[derive(Debug, Default)]
struct ToolSlot {
    /// The content-block index this call owns.
    block: Option<usize>,
    /// The call id, once the upstream sends one.
    id: String,
    /// The function name accumulated so far.
    name: String,
    /// The argument fragment accumulated so far.
    arguments: String,
}

impl AnthropicStreamConverter {
    /// Builds a converter for one reply.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
            model: model.to_owned(),
            started: false,
            next_index: 0,
            thinking_index: None,
            text_index: None,
            tools: Vec::new(),
            usage: None,
        }
    }

    /// Feeds one upstream chunk, returning the frames to write.
    pub fn feed(&mut self, chunk: &UpstreamChunk) -> Vec<Frame> {
        let mut frames = Vec::new();
        if !self.started {
            self.started = true;
            frames.push(frame(
                "message_start",
                serde_json::json!({
                    "message": {
                        "id": self.id,
                        "type": "message",
                        "role": "assistant",
                        "content": [],
                        "model": self.model,
                        "stop_reason": Value::Null,
                        "stop_sequence": Value::Null,
                        "usage": {"input_tokens": 0, "output_tokens": 0},
                    }
                }),
            ));
        }
        if let Some(usage) = chunk.usage() {
            self.usage = Some(usage.clone());
        }
        let Some(delta) = chunk.delta() else {
            return frames;
        };

        if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str)
            && !reasoning.is_empty()
        {
            frames.extend(self.open_thinking());
            frames.push(frame(
                "content_block_delta",
                serde_json::json!({
                    "index": self.thinking_index,
                    "delta": {"type": "thinking_delta", "thinking": reasoning},
                }),
            ));
        }

        if let Some(text) = delta.get("content").and_then(Value::as_str)
            && !text.is_empty()
        {
            frames.extend(self.open_text());
            frames.push(frame(
                "content_block_delta",
                serde_json::json!({
                    "index": self.text_index,
                    "delta": {"type": "text_delta", "text": text},
                }),
            ));
        }

        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                frames.extend(self.feed_tool_call(call));
            }
        }
        frames
    }

    /// Opens the thinking block, closing the text block first.
    fn open_thinking(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        if self.thinking_index.is_none() {
            frames.extend(self.close_text());
            let index = self.next_index;
            self.next_index += 1;
            self.thinking_index = Some(index);
            frames.push(frame(
                "content_block_start",
                serde_json::json!({
                    "index": index,
                    "content_block": {"type": "thinking", "thinking": ""},
                }),
            ));
        }
        frames
    }

    /// Opens the text block, closing the thinking block first.
    fn open_text(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        if self.text_index.is_none() {
            if let Some(index) = self.thinking_index.take() {
                frames.push(frame(
                    "content_block_stop",
                    serde_json::json!({"index": index}),
                ));
            }
            let index = self.next_index;
            self.next_index += 1;
            self.text_index = Some(index);
            frames.push(frame(
                "content_block_start",
                serde_json::json!({
                    "index": index,
                    "content_block": {"type": "text", "text": ""},
                }),
            ));
        }
        frames
    }

    /// Closes the text block when it is open.
    fn close_text(&mut self) -> Vec<Frame> {
        match self.text_index.take() {
            Some(index) => vec![frame(
                "content_block_stop",
                serde_json::json!({"index": index}),
            )],
            None => Vec::new(),
        }
    }

    /// Assembles one tool-call delta.
    fn feed_tool_call(&mut self, call: &Value) -> Vec<Frame> {
        let mut frames = Vec::new();
        let upstream_index = call
            .get("index")
            .and_then(Value::as_u64)
            .map_or(self.tools.len(), |value| {
                usize::try_from(value).unwrap_or(usize::MAX)
            });
        while self.tools.len() <= upstream_index {
            self.tools.push(ToolSlot::default());
        }
        // The slot is read into locals first: opening a block needs `&mut self`
        // for the index bookkeeping, which cannot overlap the slot borrow.
        let (has_block, slot_id, slot_name) = {
            let slot = &mut self.tools[upstream_index];
            if let Some(id) = call.get("id").and_then(Value::as_str)
                && !id.is_empty()
            {
                slot.id.clone_from(&id.to_owned());
            }
            if let Some(function) = call.get("function") {
                if let Some(name) = function.get("name").and_then(Value::as_str) {
                    slot.name.push_str(name);
                }
                if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                    slot.arguments.push_str(arguments);
                }
            }
            (slot.block, slot.id.clone(), slot.name.clone())
        };
        if has_block.is_none() && !slot_name.is_empty() {
            frames.extend(self.close_text());
            if let Some(index) = self.thinking_index.take() {
                frames.push(frame(
                    "content_block_stop",
                    serde_json::json!({"index": index}),
                ));
            }
            let index = self.next_index;
            self.next_index += 1;
            self.tools[upstream_index].block = Some(index);
            let id = if slot_id.is_empty() {
                format!("toolu_{}", uuid::Uuid::new_v4().simple())
            } else {
                slot_id
            };
            frames.push(frame(
                "content_block_start",
                serde_json::json!({
                    "index": index,
                    "content_block": {
                        "type": "tool_use",
                        "id": id,
                        "name": slot_name,
                        "input": {},
                    },
                }),
            ));
        }
        let arguments = std::mem::take(&mut self.tools[upstream_index].arguments);
        if !arguments.is_empty()
            && let Some(block) = self.tools[upstream_index].block
        {
            frames.push(frame(
                "content_block_delta",
                serde_json::json!({
                    "index": block,
                    "delta": {"type": "input_json_delta", "partial_json": arguments},
                }),
            ));
        }
        frames
    }

    /// Emits the terminal frames once the upstream stream ends.
    pub fn finish(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        if !self.started {
            frames.push(frame(
                "message_start",
                serde_json::json!({
                    "message": {
                        "id": self.id,
                        "type": "message",
                        "role": "assistant",
                        "content": [],
                        "model": self.model,
                        "stop_reason": Value::Null,
                        "stop_sequence": Value::Null,
                        "usage": {"input_tokens": 0, "output_tokens": 0},
                    }
                }),
            ));
        }
        frames.extend(self.close_text());
        if let Some(index) = self.thinking_index.take() {
            frames.push(frame(
                "content_block_stop",
                serde_json::json!({"index": index}),
            ));
        }
        for slot in &self.tools {
            if let Some(block) = slot.block {
                frames.push(frame(
                    "content_block_stop",
                    serde_json::json!({"index": block}),
                ));
            }
        }
        let stop_reason = if self.tools.iter().any(|slot| slot.block.is_some()) {
            "tool_use"
        } else {
            "end_turn"
        };
        frames.push(frame(
            "message_delta",
            serde_json::json!({
                "delta": {"stop_reason": stop_reason, "stop_sequence": Value::Null},
                "usage": crate::api::translate::anthropic_usage(self.usage.as_ref()),
            }),
        ));
        frames.push(frame("message_stop", serde_json::json!({})));
        frames
    }
}

/// Drops the empty padding fields the upstream adds to a delta.
fn clean_delta(delta: &Value) -> Value {
    let Some(object) = delta.as_object() else {
        return Value::Object(Map::new());
    };
    let mut cleaned = Map::new();
    for (key, value) in object {
        if NOISE_KEYS.contains(&key.as_str()) && is_empty(value) {
            continue;
        }
        if key == "finish_reason" {
            continue;
        }
        cleaned.insert(key.clone(), value.clone());
    }
    Value::Object(cleaned)
}

/// Whether a value is an empty JSON object.
fn is_empty_object(value: &Value) -> bool {
    value.as_object().is_none_or(Map::is_empty)
}

/// The delta keys that are padding when empty.
///
/// `content` is here because the upstream pads a reasoning-only delta with an
/// empty content field; forwarding it would put a stray empty string on the wire.
const NOISE_KEYS: [&str; 4] = ["content", "extra_fields", "refusal", "reasoning_content"];

/// Whether a value carries nothing.
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(object) => object.is_empty(),
        _ => false,
    }
}

/// Builds one Anthropic SSE frame.
fn frame(event: &str, payload: Value) -> Frame {
    let mut body = payload;
    if let Some(object) = body.as_object_mut() {
        object.insert("type".to_owned(), Value::String(event.to_owned()));
    }
    Frame::event(event, &body)
}

/// Builds the trailing usage frame of an `include_usage` stream.
fn usage_frame(chunk_id: &str, model: &str, usage: &Value) -> Frame {
    let object = serde_json::json!({
        "id": chunk_id,
        "object": "chat.completion.chunk",
        "created": now_secs(),
        "model": model,
        "choices": [],
        "usage": usage,
    });
    Frame::data(serde_json::to_string(&object).unwrap_or_default())
}

/// Current Unix time in seconds.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(line: &str) -> UpstreamChunk {
        UpstreamChunk::parse(line).unwrap_or_else(|| panic!("a valid chunk: {line}"))
    }

    fn chat_frames(lines: &[&str]) -> Vec<Frame> {
        let mut converter = ChatStreamConverter::new("logical");
        let mut frames = Vec::new();
        for line in lines {
            frames.extend(converter.feed(&chunk(line)));
        }
        frames.extend(converter.finish());
        frames
    }

    #[test]
    fn a_chat_stream_emits_one_id_for_the_whole_reply() {
        let frames = chat_frames(&[
            r#"data: {"id":"u1","choices":[{"delta":{"content":"a"}}]}"#,
            r#"data: {"id":"u1","choices":[{"delta":{"content":"b"}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]);
        assert_eq!(frames.len(), 3);
        for frame in &frames {
            assert!(frame.data.contains("chatcmpl-wb-"), "{frame:?}");
            assert!(frame.data.contains("\"model\":\"logical\""), "{frame:?}");
            assert!(frame.event.is_none(), "the OpenAI protocol has no events");
        }
        assert!(frames[2].data.contains("\"finish_reason\":\"stop\""));
    }

    #[test]
    fn usage_moves_to_a_trailing_choices_less_frame() {
        let frames = chat_frames(&[
            r#"data: {"choices":[{"delta":{"content":"a"}}],"usage":{"total_tokens":7}}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]);
        let last = frames.last().unwrap_or_else(|| panic!("frames"));
        assert!(last.data.contains("\"choices\":[]"), "{last:?}");
        assert!(last.data.contains("\"total_tokens\":7"), "{last:?}");
        // The in-band block must not ride along on the text frame.
        assert!(!frames[0].data.contains("usage"), "{:?}", frames[0]);
    }

    #[test]
    fn empty_delta_padding_is_dropped() {
        let frames = chat_frames(&[
            r#"data: {"choices":[{"delta":{"content":"","refusal":"","extra_fields":null}}]}"#,
        ]);
        assert!(frames.is_empty(), "a delta with only padding emits nothing");
    }

    #[test]
    fn reasoning_content_is_forwarded() {
        let frames = chat_frames(&[
            r#"data: {"choices":[{"delta":{"reasoning_content":"think"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"say"}}]}"#,
        ]);
        assert_eq!(frames.len(), 2);
        assert!(frames[0].data.contains("reasoning_content"));
        assert!(frames[1].data.contains("\"content\":\"say\""));
    }

    #[test]
    fn an_empty_stream_emits_nothing_before_the_terminator() {
        // The caller appends `data: [DONE]`, so a silent upstream still ends the
        // client's stream cleanly.
        let frames = chat_frames(&[]);
        assert!(frames.is_empty(), "{frames:?}");
    }

    fn anthropic_frames(lines: &[&str]) -> Vec<Frame> {
        let mut converter = AnthropicStreamConverter::new("logical");
        let mut frames = Vec::new();
        for line in lines {
            frames.extend(converter.feed(&chunk(line)));
        }
        frames.extend(converter.finish());
        frames
    }

    #[test]
    fn an_anthropic_stream_has_the_fixed_frame_order() {
        let frames = anthropic_frames(&[
            r#"data: {"choices":[{"delta":{"reasoning_content":"think"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"say"}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"data: {"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#,
        ]);
        let events: Vec<&str> = frames
            .iter()
            .map(|frame| frame.event.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(
            events,
            vec![
                "message_start",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop",
            ]
        );
        let start = &frames[0];
        assert_eq!(start.event.as_deref(), Some("message_start"));
        assert!(start.data.contains("\"id\":\"msg_"));
        let delta = &frames[2];
        assert!(delta.data.contains("thinking_delta"));
        let text_delta = &frames[5];
        assert!(text_delta.data.contains("text_delta"));
        let message_delta = &frames[7];
        assert!(message_delta.data.contains("\"stop_reason\":\"end_turn\""));
        assert!(message_delta.data.contains("\"input_tokens\":5"));
    }

    #[test]
    fn an_anthropic_stream_emits_tool_use_blocks() {
        let frames = anthropic_frames(&[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"f","arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}}]}"#,
        ]);
        let joined = frames
            .iter()
            .map(|frame| frame.data.as_str())
            .collect::<Vec<_>>()
            .join("");
        assert!(joined.contains("\"type\":\"tool_use\""), "{joined}");
        assert!(joined.contains("\"name\":\"f\""), "{joined}");
        assert!(joined.contains("input_json_delta"), "{joined}");
        assert!(joined.contains("\"stop_reason\":\"tool_use\""), "{joined}");
    }

    #[test]
    fn an_anthropic_stream_with_no_output_still_starts_and_stops() {
        let frames = anthropic_frames(&[]);
        // `message_start`, `message_delta` and `message_stop`: a client must
        // always see the terminal pair, even with nothing in between.
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].event.as_deref(), Some("message_start"));
        assert_eq!(frames[1].event.as_deref(), Some("message_delta"));
        assert_eq!(frames[2].event.as_deref(), Some("message_stop"));
    }
}
