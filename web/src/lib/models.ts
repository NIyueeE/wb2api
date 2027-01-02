import type { ModelEntry } from "../api/types";

export interface ModelSummary {
  context?: number;
  output?: number;
  vision: boolean;
  tools: boolean;
  reasoning: boolean;
  /** The input modalities the entry declares, e.g. `["text", "image"]`. */
  inputs: string[];
  /** Selectable reasoning effort levels, when the catalogue lists them. */
  reasoningEfforts: string[];
  /** A pinned reasoning effort when no selectable list exists. */
  fixedEffort?: string;
  /** The catalogue's default reasoning effort. */
  defaultEffort?: string;
  /** Whether the catalogue says thinking may be disabled. */
  canDisableThinking: boolean;
}

/** Reads the fields one catalogue entry supplies, tolerating its older aliases. */
export function modelSummary(entry: ModelEntry): ModelSummary {
  const vision = entry.vision ?? entry.supports_vision ?? entry.capabilities?.vision ?? false;
  const declaredInputs =
    entry.input_modalities ?? entry.modalities?.input ?? entry.architecture?.input_modalities;
  const inputs = Array.isArray(declaredInputs)
    ? Array.from(
        new Set(
          declaredInputs
            .map((modality) => String(modality))
            .filter((modality) => modality.length > 0),
        ),
      )
    : [];
  const reasoningEfforts = Array.isArray(entry.reasoning_efforts)
    ? entry.reasoning_efforts.map((effort) => String(effort)).filter((effort) => effort.length > 0)
    : [];
  const fixedEffort = entry.reasoning_fixed_effort || undefined;
  return {
    context: entry.context_length ?? entry.max_input_tokens ?? undefined,
    output: entry.max_output_tokens ?? entry.max_completion_tokens ?? undefined,
    vision,
    tools: entry.tool_calls ?? entry.supports_tool_calls ?? entry.capabilities?.tool_calls ?? false,
    reasoning:
      entry.reasoning ?? entry.supports_reasoning ?? entry.capabilities?.reasoning ?? false,
    inputs: inputs.length > 0 ? inputs : ["text", ...(vision ? ["image"] : [])],
    reasoningEfforts,
    fixedEffort,
    defaultEffort: entry.reasoning_default_effort || fixedEffort || undefined,
    canDisableThinking: entry.reasoning_can_disable === true,
  };
}
