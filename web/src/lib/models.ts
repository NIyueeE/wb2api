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

/** A saved advertised-model list resolved against the current catalogue. */
export interface ResolvedModelSelection {
  /** Catalogue ids the saved list currently covers, in catalogue order. */
  selected: string[];
  /** Saved entries that cover no model in the current catalogue. */
  stale: string[];
  /** Saved `prefix*` rules that still match at least one catalogue model. */
  patterns: string[];
}

/** Whether a configured entry (an exact id or a `prefix*` rule) covers a model. */
export function modelEntryMatches(entry: string, id: string): boolean {
  return entry.endsWith("*") ? id.startsWith(entry.slice(0, -1)) : entry === id;
}

/** Resolves the saved advertised-model list against the current catalogue. */
export function resolveModelSelection(
  saved: readonly string[],
  catalogueIds: readonly string[],
): ResolvedModelSelection {
  const selected = catalogueIds.filter((id) => saved.some((entry) => modelEntryMatches(entry, id)));
  const stale = saved.filter((entry) => !catalogueIds.some((id) => modelEntryMatches(entry, id)));
  const patterns = saved.filter(
    (entry) => entry.endsWith("*") && catalogueIds.some((id) => modelEntryMatches(entry, id)),
  );
  return { selected, stale, patterns };
}

/**
 * Builds the list to save from the current checkboxes.
 *
 * A saved `prefix*` rule that still covers all of its matches is kept as a
 * rule; once one of them is unchecked the rule is dropped and the remaining
 * models are saved by id. Stale entries are kept only while `keptStale` still
 * names them, so removing one is an explicit uncheck.
 */
export function serializeModelSelection(
  catalogueIds: readonly string[],
  selected: Iterable<string>,
  saved: readonly string[],
  keptStale: Iterable<string>,
): string[] {
  const picked = new Set(selected);
  const kept = new Set(keptStale);
  const out: string[] = [];
  const seen = new Set<string>();
  const push = (entry: string) => {
    if (!seen.has(entry)) {
      seen.add(entry);
      out.push(entry);
    }
  };
  const covered = new Set<string>();
  for (const entry of saved) {
    if (!entry.endsWith("*")) {
      continue;
    }
    const matched = catalogueIds.filter((id) => modelEntryMatches(entry, id));
    if (matched.length > 0 && matched.every((id) => picked.has(id))) {
      push(entry);
      for (const id of matched) {
        covered.add(id);
      }
    }
  }
  for (const id of catalogueIds) {
    if (picked.has(id) && !covered.has(id)) {
      push(id);
    }
  }
  for (const entry of saved) {
    if (kept.has(entry) && !catalogueIds.some((id) => modelEntryMatches(entry, id))) {
      push(entry);
    }
  }
  return out;
}

/**
 * Whether saving the dialog's current selection should clear the list.
 *
 * Clearing the list means "advertise everything", so only a config that was
 * already advertising everything may be saved that way. A listed config that
 * happens to have every current catalogue model checked must stay a listed
 * list, otherwise a model added upstream later would be advertised without the
 * operator asking for it.
 */
export function savesAsAdvertiseAll(
  advertising: "all" | "listed" | undefined,
  allSelected: boolean,
): boolean {
  return allSelected && advertising === "all";
}
