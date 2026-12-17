import type { ModelEntry } from "../api/types";

export interface ModelSummary {
  context?: number;
  output?: number;
  vision: boolean;
  tools: boolean;
  reasoning: boolean;
}

/** Reads the fields one catalogue entry supplies, tolerating its older aliases. */
export function modelSummary(entry: ModelEntry): ModelSummary {
  return {
    context: entry.context_length ?? entry.max_input_tokens ?? undefined,
    output: entry.max_output_tokens ?? entry.max_completion_tokens ?? undefined,
    vision: entry.vision ?? entry.supports_vision ?? entry.capabilities?.vision ?? false,
    tools: entry.tool_calls ?? entry.supports_tool_calls ?? entry.capabilities?.tool_calls ?? false,
    reasoning:
      entry.reasoning ?? entry.supports_reasoning ?? entry.capabilities?.reasoning ?? false,
  };
}
