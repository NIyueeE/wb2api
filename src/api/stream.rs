//! Turning an upstream Chat Completions stream into client-facing SSE frames.
//!
//! Both converters are plain state machines with a `feed` / `finish` pair, so a
//! frame sequence can be asserted without a network or a runtime. The upstream
//! shape and the client shape differ enough that keeping the two conversions
//! side by side is the clearest way to see they agree.

use serde_json::{Map, Value};

use crate::api::translate::{namespace_attribute, namespace_of, unwrap_custom_input};
use crate::upstream::sse::{FallbackSlot, UpstreamChunk, bounded_tool_index, fallback_tool_slot};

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
    /// Whether any content, reasoning or tool delta has been emitted.
    emitted: bool,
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
            emitted: false,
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
            if crate::upstream::sse::supersedes_usage(self.usage.as_ref(), usage) {
                self.usage = Some(usage.clone());
            }
        }
        if let Some(delta) = chunk.delta() {
            let delta = clean_delta(delta);
            if !is_empty_object(&delta) {
                self.emitted = true;
                frames.push(self.frame(Some(&delta), None));
            }
        }
        if let Some(reason) = chunk.finish_reason() {
            self.pending_finish = Some(reason.to_owned());
        }
        frames
    }

    /// Emits the protocol's error frame for a stream that cannot continue.
    pub fn fail(&mut self, message: &str) -> Vec<Frame> {
        vec![Frame::data(
            serde_json::json!({
                "error": {
                    "message": message,
                    "type": "upstream_error",
                    "code": null,
                }
            })
            .to_string(),
        )]
    }

    /// Emits the terminal frames once the upstream stream ends.
    pub fn finish(&mut self) -> Vec<Frame> {
        if !self.emitted {
            // A stream that finished without producing any text, reasoning or
            // tool call is not a successful empty answer: tell the client so it
            // can retry instead of showing a blank reply.
            let mut frames = self.fail("empty upstream stream");
            if let Some(usage) = self.usage.take() {
                frames.push(usage_frame(&self.chunk_id, &self.model, &usage));
            }
            return frames;
        }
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
    /// The upstream finish reason, when one was seen.
    finish_reason: Option<String>,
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
            finish_reason: None,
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
        if let Some(usage) = chunk.usage()
            && crate::upstream::sse::supersedes_usage(self.usage.as_ref(), usage)
        {
            self.usage = Some(usage.clone());
        }
        if let Some(reason) = chunk.finish_reason() {
            self.finish_reason = Some(reason.to_owned());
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

    /// Emits the Anthropic error event for a stream that cannot continue.
    pub fn fail(&mut self, message: &str) -> Vec<Frame> {
        vec![frame(
            "error",
            serde_json::json!({
                "error": {
                    "type": "api_error",
                    "message": message,
                }
            }),
        )]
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
        let id_hint = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let function = call.get("function");
        let name = function
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let arguments = function
            .and_then(|function| function.get("arguments"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let position = self.resolve_tool_position(call, id_hint, name);
        {
            let slot = &mut self.tools[position];
            if let Some(id) = id_hint {
                slot.id.clear();
                slot.id.push_str(id);
            }
            slot.name.push_str(name);
            slot.arguments.push_str(arguments);
        }
        // The slot is read into locals first: opening a block needs `&mut self`
        // for the index bookkeeping, which cannot overlap the slot borrow.
        let (has_block, slot_id, slot_name) = {
            let slot = &self.tools[position];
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
            self.tools[position].block = Some(index);
            let id = if slot_id.is_empty() {
                format!("toolu_{}", uuid::Uuid::new_v4().simple())
            } else {
                slot_id
            };
            self.tools[position].id.clone_from(&id);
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
        if let Some(block) = self.tools[position].block {
            let arguments = std::mem::take(&mut self.tools[position].arguments);
            if arguments.is_empty() {
                return frames;
            }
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

    /// Picks the slot one tool-call delta belongs to.
    ///
    /// A valid upstream index addresses its slot directly; a missing or absurd
    /// index reuses a slot matched by call id or the latest slot, so a
    /// continuation delta cannot open a nameless slot that drops its arguments.
    fn resolve_tool_position(&mut self, call: &Value, id_hint: Option<&str>, name: &str) -> usize {
        if let Some(index) = bounded_tool_index(call) {
            while self.tools.len() <= index {
                self.tools.push(ToolSlot::default());
            }
            return index;
        }
        let id_match =
            id_hint.and_then(|id| self.tools.iter().position(|slot| slot.id.as_str() == id));
        let last_named = self.tools.last().is_some_and(|slot| !slot.name.is_empty());
        match fallback_tool_slot(
            id_match,
            id_hint,
            !name.is_empty(),
            self.tools.len(),
            last_named,
        ) {
            FallbackSlot::Existing(position) => position,
            FallbackSlot::Append => {
                self.tools.push(ToolSlot::default());
                self.tools.len() - 1
            }
        }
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
        let mapped = crate::api::translate::anthropic_stop_reason(self.finish_reason.as_deref());
        let stop_reason =
            if mapped == "end_turn" && self.tools.iter().any(|slot| slot.block.is_some()) {
                "tool_use"
            } else {
                mapped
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
        if key == "tool_calls" && is_empty(value) {
            continue;
        }
        if key == "function_call"
            && value
                .get("name")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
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

/// One tool call being accumulated across chunks.
#[derive(Debug, Clone)]
struct ToolCallItem {
    /// The upstream's index for this call.
    index: usize,
    /// The item id the client sees.
    item_id: String,
    /// The call id, minted when the upstream sends none.
    call_id: String,
    /// The flat name the upstream used.
    raw_name: String,
    /// The tool name the client knows.
    name: String,
    /// The namespace the client declared, when it came from a namespace tool.
    namespace: Option<String>,
    /// Whether this is a freeform (`custom`) tool call.
    custom: bool,
    /// The accumulated arguments.
    arguments: String,
    /// The output index this item occupies once announced.
    output_index: Option<usize>,
    /// Whether the added event has been emitted.
    announced: bool,
}

/// The state machine behind a Responses API streaming response.
///
/// The upstream speaks Chat Completions, so this converter invents the item
/// structure the Responses protocol expects: one reasoning item, one message
/// item and one item per tool call, each announced before its first delta and
/// closed after its last. The event names and the `sequence_number` on every
/// frame are what a client uses to stitch the items together, so they are
/// emitted in the order the protocol specifies rather than as the deltas
/// happen to arrive.
#[derive(Debug)]
pub struct ResponsesStreamConverter {
    /// The id every frame of this reply carries.
    response_id: String,
    /// The model id the client asked for.
    model: String,
    /// What to echo back on the response objects.
    meta: crate::api::translate::ResponsesMeta,
    /// The reasoning item id.
    reasoning_id: String,
    /// The message item id.
    message_id: String,
    /// The running sequence number.
    sequence: u64,
    /// The next free output index.
    next_output_index: usize,
    /// The output index of the reasoning item, once announced.
    reasoning_index: Option<usize>,
    /// The output index of the message item, once announced.
    message_index: Option<usize>,
    /// The concatenated reasoning trace.
    reasoning: String,
    /// The concatenated text.
    text: String,
    /// Whether the reasoning item has been announced.
    reasoning_open: bool,
    /// Whether the message item has been announced.
    message_open: bool,
    /// The tool calls, in the order the upstream indexed them.
    tool_calls: Vec<ToolCallItem>,
    /// The last usage block seen.
    usage: Option<Value>,
    /// The finish reason held back until everything is flushed.
    finish: Option<String>,
}

impl ResponsesStreamConverter {
    /// Builds a converter for one reply.
    #[must_use]
    pub fn new(model: &str, meta: crate::api::translate::ResponsesMeta) -> Self {
        Self {
            response_id: format!("resp_{}", uuid::Uuid::new_v4().simple()),
            model: model.to_owned(),
            meta,
            reasoning_id: format!("rs_{}", uuid::Uuid::new_v4().simple()),
            message_id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
            sequence: 0,
            next_output_index: 0,
            reasoning_index: None,
            message_index: None,
            reasoning: String::new(),
            text: String::new(),
            reasoning_open: false,
            message_open: false,
            tool_calls: Vec::new(),
            usage: None,
            finish: None,
        }
    }

    /// The opening frames: `response.created` and `response.in_progress`.
    ///
    /// A client that has seen neither cannot render anything, so they go out
    /// before the first delta rather than with it.
    pub fn start(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        if self.sequence > 0 {
            return frames;
        }
        let created = self.response("in_progress");
        frames.push(self.event(
            "response.created",
            serde_json::json!({"response": created.clone()}),
        ));
        frames.push(self.event(
            "response.in_progress",
            serde_json::json!({"response": created}),
        ));
        frames
    }

    /// Feeds one upstream chunk, returning the frames to write.
    pub fn feed(&mut self, chunk: &UpstreamChunk) -> Vec<Frame> {
        let mut frames = self.start();
        if let Some(usage) = chunk.usage()
            && crate::upstream::sse::supersedes_usage(self.usage.as_ref(), usage)
        {
            self.usage = Some(usage.clone());
        }
        if let Some(reason) = chunk.finish_reason() {
            self.finish = Some(reason.to_owned());
        }
        let Some(delta) = chunk.delta() else {
            return frames;
        };
        let delta = clean_delta(delta);
        frames.extend(self.feed_reasoning(&delta));
        frames.extend(self.feed_content(&delta));
        frames.extend(self.feed_tool_calls(&delta));
        frames
    }

    /// Emits the terminal `response.failed` event for a broken stream.
    pub fn fail(&mut self, message: &str) -> Vec<Frame> {
        let mut frames = self.start();
        let mut response = self.response("failed");
        response["error"] = serde_json::json!({
            "code": "upstream_error",
            "message": message,
        });
        frames.push(self.event("response.failed", serde_json::json!({"response": response})));
        frames
    }

    /// The reasoning trace: announce the item, then stream its deltas.
    fn feed_reasoning(&mut self, delta: &Value) -> Vec<Frame> {
        let mut frames = Vec::new();
        let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str) else {
            return frames;
        };
        if reasoning.is_empty() {
            return frames;
        }
        self.reasoning.push_str(reasoning);
        if !self.reasoning_open {
            self.reasoning_open = true;
            let index = self.take_output_index();
            self.reasoning_index = Some(index);
            frames.push(self.event(
                "response.output_item.added",
                serde_json::json!({
                    "output_index": index,
                    "item": self.reasoning_item("in_progress"),
                }),
            ));
            frames.push(self.event(
                "response.reasoning_summary_part.added",
                serde_json::json!({
                    "item_id": self.reasoning_id,
                    "output_index": index,
                    "summary_index": 0,
                    "part": {"type": "summary_text", "text": ""},
                }),
            ));
        }
        frames.push(self.event(
            "response.reasoning_summary_text.delta",
            serde_json::json!({
                "item_id": self.reasoning_id,
                "output_index": self.reasoning_index.unwrap_or_default(),
                "summary_index": 0,
                "delta": reasoning,
            }),
        ));
        frames
    }

    /// The answer text: announce the message item, then stream its deltas.
    fn feed_content(&mut self, delta: &Value) -> Vec<Frame> {
        let mut frames = Vec::new();
        let Some(content) = delta.get("content").and_then(Value::as_str) else {
            return frames;
        };
        if content.is_empty() {
            return frames;
        }
        self.text.push_str(content);
        if !self.message_open {
            self.open_message(&mut frames);
        }
        frames.push(self.event(
            "response.output_text.delta",
            serde_json::json!({
                "item_id": self.message_id,
                "output_index": self.message_index.unwrap_or_default(),
                "content_index": 0,
                "delta": content,
            }),
        ));
        frames
    }

    /// The tool calls: one item each, announced before its first delta.
    fn feed_tool_calls(&mut self, delta: &Value) -> Vec<Frame> {
        let mut frames = Vec::new();
        let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) else {
            return frames;
        };
        for call in calls {
            let id_hint = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let raw_name = call
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let arguments_chunk = call
                .get("function")
                .and_then(|function| function.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let index = self.resolve_tool_index(call, raw_name, id_hint);
            let position = self.ensure_tool_slot(index, id_hint);
            frames.extend(self.update_tool_delta(position, raw_name, arguments_chunk, id_hint));
        }
        frames
    }

    /// Picks the upstream index for one tool delta, tolerating a missing one.
    ///
    /// The shared fallback keeps the missing-index rule identical to the other
    /// converters: a valid index addresses its slot, a known call id continues
    /// that call, and an unnamed continuation stays on the latest slot instead
    /// of opening one that would drop its arguments. An absurd index is treated
    /// like a missing one rather than trusted.
    fn resolve_tool_index(&self, call: &Value, raw_name: &str, id_hint: Option<&str>) -> usize {
        if let Some(index) = bounded_tool_index(call) {
            return index;
        }
        let id_match =
            id_hint.and_then(|id| self.tool_calls.iter().position(|item| item.call_id == id));
        let last_named = self
            .tool_calls
            .last()
            .is_some_and(|item| !item.raw_name.is_empty());
        match fallback_tool_slot(
            id_match,
            id_hint,
            !raw_name.is_empty(),
            self.tool_calls.len(),
            last_named,
        ) {
            FallbackSlot::Existing(position) => self.tool_calls[position].index,
            FallbackSlot::Append => self
                .tool_calls
                .iter()
                .map(|item| item.index)
                .max()
                .map_or(0, |index| index.saturating_add(1)),
        }
    }

    /// Finds or appends the accumulator for one upstream tool index.
    fn ensure_tool_slot(&mut self, index: usize, id_hint: Option<&str>) -> usize {
        if let Some(position) = self.tool_calls.iter().position(|item| item.index == index) {
            return position;
        }
        self.tool_calls.push(ToolCallItem {
            index,
            item_id: String::new(),
            call_id: id_hint.unwrap_or_default().to_owned(),
            raw_name: String::new(),
            name: String::new(),
            namespace: None,
            custom: false,
            arguments: String::new(),
            output_index: None,
            announced: false,
        });
        self.tool_calls.len() - 1
    }

    /// Applies one tool delta and emits its frames once the call is announced.
    fn update_tool_delta(
        &mut self,
        position: usize,
        raw_name: &str,
        arguments_chunk: &str,
        id_hint: Option<&str>,
    ) -> Vec<Frame> {
        let announce = {
            let slot = &mut self.tool_calls[position];
            if !slot.announced {
                if slot.call_id.is_empty()
                    && let Some(id) = id_hint
                {
                    id.clone_into(&mut slot.call_id);
                }
                slot.raw_name.push_str(raw_name);
            }
            slot.arguments.push_str(arguments_chunk);
            !slot.announced && !slot.raw_name.is_empty()
        };
        if announce {
            return self.announce_tool_call(position);
        }
        if self.tool_calls[position].announced
            && !self.tool_calls[position].custom
            && !arguments_chunk.is_empty()
        {
            let entry = self.tool_calls[position].clone();
            return vec![self.event(
                "response.function_call_arguments.delta",
                serde_json::json!({
                    "item_id": entry.item_id,
                    "output_index": entry.output_index.unwrap_or_default(),
                    "call_id": entry.call_id,
                    "delta": arguments_chunk,
                }),
            )];
        }
        Vec::new()
    }

    /// Announces one buffered tool call and releases its buffered arguments.
    fn announce_tool_call(&mut self, position: usize) -> Vec<Frame> {
        let reserved_index = self.take_output_index();
        let (item_id, call_id, name, namespace, custom, output_index) = {
            let slot = &mut self.tool_calls[position];
            let raw = slot.raw_name.clone();
            let custom = self.meta.custom_names.iter().any(|known| known == &raw);
            let name = namespace_of(&raw, &self.meta.namespace_map).unwrap_or_else(|| raw.clone());
            let namespace = namespace_attribute(&raw, &self.meta.namespace_map);
            if slot.call_id.is_empty() {
                slot.call_id = format!("call_{}", uuid::Uuid::new_v4().simple());
            }
            slot.item_id = format!(
                "{}_{}",
                if custom { "ctc" } else { "fc" },
                uuid::Uuid::new_v4().simple()
            );
            slot.custom = custom;
            slot.name.clone_from(&name);
            slot.namespace.clone_from(&namespace);
            slot.output_index = Some(reserved_index);
            slot.announced = true;
            (
                slot.item_id.clone(),
                slot.call_id.clone(),
                name,
                namespace,
                custom,
                reserved_index,
            )
        };
        let mut added = if custom {
            serde_json::json!({
                "id": item_id,
                "type": "custom_tool_call",
                "status": "in_progress",
                "call_id": call_id,
                "name": name,
                "input": "",
            })
        } else {
            serde_json::json!({
                "id": item_id,
                "type": "function_call",
                "status": "in_progress",
                "call_id": call_id,
                "name": name,
                "arguments": "",
            })
        };
        if let Some(namespace) = &namespace {
            added["namespace"] = Value::String(namespace.clone());
        }
        let mut frames = vec![self.event(
            "response.output_item.added",
            serde_json::json!({
                "output_index": output_index,
                "item": added,
            }),
        )];
        let arguments = self.tool_calls[position].arguments.clone();
        if !custom && !arguments.is_empty() {
            frames.push(self.event(
                "response.function_call_arguments.delta",
                serde_json::json!({
                    "item_id": item_id,
                    "output_index": output_index,
                    "call_id": call_id,
                    "delta": arguments,
                }),
            ));
        }
        frames
    }

    /// Emits the closing frames once the upstream stream ends.
    pub fn finish(&mut self) -> Vec<Frame> {
        let mut frames = self.start();
        self.close_reasoning(&mut frames);
        let dropped_truncated = self.close_tool_calls(&mut frames);

        let reason = self.finish.take().unwrap_or_else(|| "stop".to_owned());
        // A model that spent the whole turn on reasoning and produced no text or
        // tool call did not answer. Report a failed response so a client retries
        // instead of treating the empty turn as finished (a length stop is
        // already represented as `incomplete`, so it is not overridden here).
        let reasoning_only = self.text.trim().is_empty()
            && !self.reasoning.trim().is_empty()
            && self.tool_calls.is_empty()
            && reason != "length";
        if reasoning_only {
            let mut response = self.response("failed");
            response["error"] = serde_json::json!({
                "code": "empty_reasoning_only",
                "message": "upstream returned reasoning without output text; retry",
            });
            frames.push(self.event("response.failed", serde_json::json!({"response": response})));
            return frames;
        }
        self.close_message(&mut frames);

        let incomplete = reason == "length" || dropped_truncated;
        let mut response = self.response("completed");
        if incomplete {
            response["status"] = Value::String("incomplete".to_owned());
            if reason == "length" {
                response["incomplete_details"] = serde_json::json!({"reason": "max_output_tokens"});
            }
        }
        let event = if incomplete {
            "response.incomplete"
        } else {
            "response.completed"
        };
        frames.push(self.event(event, serde_json::json!({"response": response})));
        frames
    }

    /// Closes the reasoning item when the upstream produced one.
    fn close_reasoning(&mut self, frames: &mut Vec<Frame>) {
        if !self.reasoning_open {
            return;
        }
        let output_index = self.reasoning_index.unwrap_or_default();
        frames.push(self.event(
            "response.reasoning_summary_text.done",
            serde_json::json!({
                "item_id": self.reasoning_id,
                "output_index": output_index,
                "summary_index": 0,
                "text": self.reasoning,
            }),
        ));
        frames.push(self.event(
            "response.reasoning_summary_part.done",
            serde_json::json!({
                "item_id": self.reasoning_id,
                "output_index": output_index,
                "summary_index": 0,
                "part": {"type": "summary_text", "text": self.reasoning},
            }),
        ));
        frames.push(self.event(
            "response.output_item.done",
            serde_json::json!({"output_index": output_index, "item": self.reasoning_item("completed")}),
        ));
    }

    /// Closes every complete tool call; half-written arguments are dropped.
    fn close_tool_calls(&mut self, frames: &mut Vec<Frame>) -> bool {
        let dropped_truncated = self.tool_calls.iter().any(|entry| {
            entry.announced && crate::upstream::sse::is_truncated_arguments(&entry.arguments)
        });
        self.tool_calls.retain(|entry| {
            entry.announced && !crate::upstream::sse::is_truncated_arguments(&entry.arguments)
        });
        let completed_calls = self.tool_calls.clone();
        for entry in completed_calls {
            let Some(output_index) = entry.output_index else {
                continue;
            };
            if entry.custom {
                let input = unwrap_custom_input(&entry.arguments);
                if !input.is_empty() {
                    frames.push(self.event(
                        "response.custom_tool_call_input.delta",
                        serde_json::json!({
                            "item_id": entry.item_id,
                            "output_index": output_index,
                            "call_id": entry.call_id,
                            "delta": input,
                        }),
                    ));
                }
                frames.push(self.event(
                    "response.custom_tool_call_input.done",
                    serde_json::json!({
                        "item_id": entry.item_id,
                        "output_index": output_index,
                        "call_id": entry.call_id,
                        "input": input,
                    }),
                ));
            } else {
                frames.push(self.event(
                    "response.function_call_arguments.done",
                    serde_json::json!({
                        "item_id": entry.item_id,
                        "output_index": output_index,
                        "call_id": entry.call_id,
                        "arguments": entry.arguments,
                    }),
                ));
            }
            frames.push(self.event(
                "response.output_item.done",
                serde_json::json!({
                    "output_index": output_index,
                    "item": tool_call_item(&entry),
                }),
            ));
        }
        dropped_truncated
    }

    /// Closes the message item, opening an empty one when nothing was produced.
    fn close_message(&mut self, frames: &mut Vec<Frame>) {
        if !self.reasoning_open && !self.message_open && self.tool_calls.is_empty() {
            // An upstream that ended without any output still needs one item a
            // client can render.
            self.open_message(frames);
        }
        if !self.message_open {
            return;
        }
        let output_index = self.message_index.unwrap_or_default();
        frames.push(self.event(
            "response.output_text.done",
            serde_json::json!({
                "item_id": self.message_id,
                "output_index": output_index,
                "content_index": 0,
                "text": self.text,
            }),
        ));
        frames.push(self.event(
            "response.content_part.done",
            serde_json::json!({
                "item_id": self.message_id,
                "output_index": output_index,
                "content_index": 0,
                "part": {"type": "output_text", "text": self.text, "annotations": []},
            }),
        ));
        frames.push(self.event(
            "response.output_item.done",
            serde_json::json!({"output_index": output_index, "item": self.message_item("completed")}),
        ));
    }

    /// Announces the message item and its first content part.
    fn open_message(&mut self, frames: &mut Vec<Frame>) {
        if self.message_open {
            return;
        }
        self.message_open = true;
        let output_index = self.take_output_index();
        self.message_index = Some(output_index);
        frames.push(self.event(
            "response.output_item.added",
            serde_json::json!({
                "output_index": output_index,
                "item": self.message_item("in_progress"),
            }),
        ));
        frames.push(self.event(
            "response.content_part.added",
            serde_json::json!({
                "item_id": self.message_id,
                "output_index": output_index,
                "content_index": 0,
                "part": {"type": "output_text", "text": "", "annotations": []},
            }),
        ));
    }

    /// Reserves the next output index.
    fn take_output_index(&mut self) -> usize {
        let index = self.next_output_index;
        self.next_output_index = self.next_output_index.saturating_add(1);
        index
    }

    /// The completed output items in output-index order.
    fn output_items(&self) -> Vec<Value> {
        let mut items: Vec<(usize, Value)> = Vec::new();
        if self.reasoning_open
            && let Some(index) = self.reasoning_index
        {
            items.push((index, self.reasoning_item("completed")));
        }
        if self.message_open
            && let Some(index) = self.message_index
        {
            items.push((index, self.message_item("completed")));
        }
        for call in &self.tool_calls {
            if let Some(index) = call.output_index {
                items.push((index, tool_call_item(call)));
            }
        }
        items.sort_by_key(|(index, _)| *index);
        items.into_iter().map(|(_, item)| item).collect()
    }

    /// The reasoning item in its current state.
    fn reasoning_item(&self, status: &str) -> Value {
        serde_json::json!({
            "id": self.reasoning_id,
            "type": "reasoning",
            "status": status,
            "summary": [{"type": "summary_text", "text": self.reasoning}],
        })
    }

    /// The message item in its current state.
    fn message_item(&self, status: &str) -> Value {
        let content = if self.text.is_empty() {
            Vec::new()
        } else {
            vec![serde_json::json!({"type": "output_text", "text": self.text, "annotations": []})]
        };
        serde_json::json!({
            "id": self.message_id,
            "type": "message",
            "status": status,
            "role": "assistant",
            "content": content,
        })
    }

    /// The response object every envelope carries.
    ///
    /// `usage` is omitted rather than sent as `null` until the upstream has
    /// reported one: a client that reads the field should not have to tell an
    /// absent block from an empty one.
    fn response(&self, status: &str) -> Value {
        let mut object = serde_json::json!({
            "id": self.response_id,
            "object": "response",
            "created_at": now_secs(),
            "status": status,
            "model": self.model,
            "output": self.output_items(),
            "output_text": self.text,
            "parallel_tool_calls": self.meta.parallel_tool_calls,
            "tool_choice": self.meta.tool_choice,
            "tools": self.meta.tools,
            "metadata": {},
        });
        if let Some(usage) = self
            .usage
            .clone()
            .and_then(|u| crate::api::translate::responses_usage_public(&u))
        {
            object["usage"] = usage;
        }
        object
    }

    /// One named event frame with a sequence number.
    fn event(&mut self, name: &str, mut payload: Value) -> Frame {
        self.sequence += 1;
        if let Some(object) = payload.as_object_mut() {
            object.insert("type".to_owned(), Value::String(name.to_owned()));
            object.insert("sequence_number".to_owned(), Value::from(self.sequence));
        }
        Frame::event(name, &payload)
    }
}

/// The completed item for one tool call, as a function or custom call.
fn tool_call_item(call: &ToolCallItem) -> Value {
    let mut item = if call.custom {
        serde_json::json!({
            "id": call.item_id,
            "type": "custom_tool_call",
            "status": "completed",
            "call_id": call.call_id,
            "name": call.name,
            "input": unwrap_custom_input(&call.arguments),
        })
    } else {
        serde_json::json!({
            "id": call.item_id,
            "type": "function_call",
            "status": "completed",
            "call_id": call.call_id,
            "name": call.name,
            "arguments": call.arguments,
        })
    };
    if let Some(namespace) = &call.namespace {
        item["namespace"] = Value::String(namespace.clone());
    }
    item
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
        let mut converter = ChatStreamConverter::new("logical");
        let frames = converter.feed(&chunk(
            r#"data: {"choices":[{"delta":{"content":"","refusal":"","extra_fields":null}}]}"#,
        ));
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
    fn an_empty_stream_reports_an_error_before_the_terminator() {
        // A stream that produced no text, reasoning or tool call is not a
        // successful empty answer; the caller still appends `data: [DONE]`.
        let frames = chat_frames(&[]);
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert!(
            frames[0].data.contains("empty upstream stream"),
            "{frames:?}"
        );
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

    #[test]
    fn a_broken_stream_emits_the_protocol_error_frame() {
        let chat = ChatStreamConverter::new("logical").fail("upstream went away");
        assert!(chat[0].data.contains("\"type\":\"upstream_error\""));
        assert!(chat[0].data.contains("upstream went away"));

        let anthropic = AnthropicStreamConverter::new("logical").fail("upstream went away");
        assert_eq!(anthropic[0].event.as_deref(), Some("error"));
        assert!(anthropic[0].data.contains("\"type\":\"error\""));

        let responses = ResponsesStreamConverter::new(
            "logical",
            crate::api::translate::ResponsesMeta::default(),
        )
        .fail("upstream went away");
        assert!(
            responses
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.failed"))
        );
        assert!(
            responses
                .iter()
                .any(|frame| frame.data.contains("\"status\":\"failed\""))
        );
    }

    fn responses_frames(lines: &[&str], meta: crate::api::translate::ResponsesMeta) -> Vec<Frame> {
        let mut converter = ResponsesStreamConverter::new("logical", meta);
        let mut frames = Vec::new();
        for line in lines {
            frames.extend(converter.feed(&chunk(line)));
        }
        frames.extend(converter.finish());
        frames
    }

    fn frame_json(frame: &Frame) -> Value {
        serde_json::from_str(&frame.data).unwrap_or(Value::Null)
    }

    #[test]
    fn a_responses_completion_carries_its_output_items() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"reasoning_content":"think"}}]}"#,
                r#"data: {"choices":[{"delta":{"content":"Hello"}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                r#"data: {"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        let completed = frames
            .iter()
            .find(|frame| frame.event.as_deref() == Some("response.completed"))
            .map_or(Value::Null, frame_json);
        let output = completed["response"]["output"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(output.len(), 2, "{completed}");
        assert_eq!(output[0]["type"], "reasoning");
        assert_eq!(output[0]["summary"][0]["text"], "think");
        assert_eq!(output[1]["type"], "message");
        assert_eq!(output[1]["content"][0]["text"], "Hello");
        assert_eq!(completed["response"]["output_text"], "Hello");
        assert_eq!(completed["response"]["usage"]["input_tokens"], 5);
    }

    #[test]
    fn a_tool_call_opened_before_text_keeps_a_distinct_output_index() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"f","arguments":"{}"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{"content":"after"}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        let completed = frames
            .iter()
            .find(|frame| frame.event.as_deref() == Some("response.completed"))
            .map_or(Value::Null, frame_json);
        let output = completed["response"]["output"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(output.len(), 2, "{completed}");
        assert_eq!(output[0]["type"], "function_call");
        assert_eq!(output[1]["type"], "message");
    }

    #[test]
    fn a_custom_tool_call_is_streamed_and_completed_as_custom() {
        let meta = crate::api::translate::ResponsesMeta {
            custom_names: vec!["exec".to_owned()],
            ..crate::api::translate::ResponsesMeta::default()
        };
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"exec","arguments":"{\"input\":\"ls\"}"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ],
            meta,
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.custom_tool_call_input.done")),
            "{frames:?}"
        );
        let completed = frames
            .iter()
            .find(|frame| frame.event.as_deref() == Some("response.completed"))
            .map_or(Value::Null, frame_json);
        let item = &completed["response"]["output"][0];
        assert_eq!(item["type"], "custom_tool_call");
        assert_eq!(item["input"], "ls");
        assert_eq!(item["name"], "exec");
        let deltas: Vec<&str> = frames
            .iter()
            .filter(|frame| frame.event.as_deref() == Some("response.custom_tool_call_input.delta"))
            .map(|frame| frame.data.as_str())
            .collect();
        assert_eq!(deltas.len(), 1, "{frames:?}");
        assert!(
            deltas[0].contains("\"delta\":\"ls\""),
            "custom deltas carry the unwrapped input, not the wrapper JSON: {}",
            deltas[0]
        );
    }

    #[test]
    fn a_tool_call_announced_after_arguments_keeps_its_name_and_arguments() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"a\":1}"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"f"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        let completed = frames
            .iter()
            .find(|frame| frame.event.as_deref() == Some("response.completed"))
            .map_or(Value::Null, frame_json);
        let item = &completed["response"]["output"][0];
        assert_eq!(item["name"], "f");
        assert_eq!(item["call_id"], "c1");
        assert_eq!(item["arguments"], "{\"a\":1}");
    }

    #[test]
    fn a_finish_reason_without_a_delta_still_marks_the_response_incomplete() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#,
                r#"data: {"choices":[{"finish_reason":"length"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.incomplete")),
            "{frames:?}"
        );
    }

    #[test]
    fn an_anthropic_tool_call_keeps_arguments_that_arrive_before_the_name() {
        let frames = anthropic_frames(&[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"f","arguments":"1}"}}]}}]}"#,
        ]);
        let joined = frames
            .iter()
            .map(|frame| frame.data.as_str())
            .collect::<Vec<_>>()
            .join("");
        assert!(joined.contains("\"name\":\"f\""), "{joined}");
        assert!(
            joined.contains("\"partial_json\":\"{\\\"a\\\":1}\""),
            "the buffered arguments are emitted once the block is open: {joined}"
        );
    }

    #[test]
    fn a_namespaced_tool_call_carries_its_namespace() {
        let meta = crate::api::translate::ResponsesMeta {
            namespace_map: vec![("db__query".to_owned(), "query".to_owned())],
            ..crate::api::translate::ResponsesMeta::default()
        };
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"db__query","arguments":"{}"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ],
            meta,
        );
        let completed = frames
            .iter()
            .find(|frame| frame.event.as_deref() == Some("response.completed"))
            .map_or(Value::Null, frame_json);
        let item = &completed["response"]["output"][0];
        assert_eq!(item["name"], "query");
        assert_eq!(item["namespace"], "db");
    }

    #[test]
    fn a_truncated_tool_call_is_not_closed_as_completed() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"f","arguments":"{\"a\":"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        assert!(
            !frames.iter().any(
                |frame| frame.event.as_deref() == Some("response.function_call_arguments.done")
            ),
            "{frames:?}"
        );
        let completed = frames
            .iter()
            .find(|frame| {
                matches!(
                    frame.event.as_deref(),
                    Some("response.incomplete" | "response.failed")
                )
            })
            .map_or(Value::Null, frame_json);
        let output = completed["response"]["output"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert!(
            output.iter().all(|item| item["type"] != "function_call"),
            "the truncated call must not survive: {completed}"
        );
        assert_eq!(completed["type"], "response.incomplete");
        assert_eq!(completed["response"]["status"], "incomplete");
    }

    #[test]
    fn a_length_stop_emits_response_incomplete() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.incomplete")),
            "{frames:?}"
        );
        assert!(
            !frames
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.completed")),
            "{frames:?}"
        );
    }

    #[test]
    fn a_reasoning_only_stream_fails_instead_of_completing() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"reasoning_content":"only thinking"}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.failed")),
            "{frames:?}"
        );
        assert!(
            !frames
                .iter()
                .any(|frame| frame.event.as_deref() == Some("response.completed")),
            "{frames:?}"
        );
    }

    #[test]
    fn an_anthropic_tool_call_continuation_without_an_index_reuses_the_open_block() {
        let frames = anthropic_frames(&[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"f","arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"1}"}}]}}]}"#,
        ]);
        let starts = frames
            .iter()
            .filter(|frame| frame.event.as_deref() == Some("content_block_start"))
            .count();
        assert_eq!(starts, 1, "{frames:?}");
        let deltas: Vec<&str> = frames
            .iter()
            .filter(|frame| frame.event.as_deref() == Some("content_block_delta"))
            .map(|frame| frame.data.as_str())
            .collect();
        assert_eq!(deltas.len(), 2, "{frames:?}");
        let joined = deltas.join("");
        assert!(joined.contains("{\\\"a\\\":"), "{joined}");
        assert!(joined.contains("1}"), "{joined}");
    }

    #[test]
    fn an_anthropic_tool_call_with_a_late_name_and_no_index_keeps_its_arguments() {
        let frames = anthropic_frames(&[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"f","arguments":"1}"}}]}}]}"#,
        ]);
        let joined = frames
            .iter()
            .map(|frame| frame.data.as_str())
            .collect::<Vec<_>>()
            .join("");
        assert!(joined.contains("\"name\":\"f\""), "{joined}");
        assert!(
            joined.contains("\"partial_json\":\"{\\\"a\\\":1}\""),
            "the buffered arguments are emitted once the block opens: {joined}"
        );
    }

    #[test]
    fn an_absurd_anthropic_tool_index_does_not_grow_the_slot_table() {
        let frames = anthropic_frames(&[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":18446744073709551615,"id":"c1","function":{"name":"f","arguments":"{}"}}]}}]}"#,
        ]);
        let starts = frames
            .iter()
            .filter(|frame| frame.event.as_deref() == Some("content_block_start"))
            .count();
        assert_eq!(starts, 1, "{frames:?}");
        let joined = frames
            .iter()
            .map(|frame| frame.data.as_str())
            .collect::<Vec<_>>()
            .join("");
        assert!(joined.contains("\"partial_json\":\"{}\""), "{joined}");
    }

    #[test]
    fn a_responses_tool_call_continuation_without_an_index_reuses_the_open_call() {
        let frames = responses_frames(
            &[
                r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"f","arguments":"{\"a\":"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"1}"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ],
            crate::api::translate::ResponsesMeta::default(),
        );
        let completed = frames
            .iter()
            .find(|frame| frame.event.as_deref() == Some("response.completed"))
            .map_or(Value::Null, frame_json);
        let output = completed["response"]["output"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(output.len(), 1, "{completed}");
        assert_eq!(output[0]["arguments"], "{\"a\":1}");
    }

    #[test]
    fn an_absurd_responses_tool_index_is_treated_as_missing() {
        let mut converter = ResponsesStreamConverter::new(
            "logical",
            crate::api::translate::ResponsesMeta::default(),
        );
        converter.feed(&chunk(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":18446744073709551615,"id":"c1","function":{"name":"f","arguments":"{}"}}]}}]}"#,
        ));
        assert_eq!(converter.tool_calls.len(), 1);
        assert_eq!(converter.tool_calls[0].index, 0);
    }
}
