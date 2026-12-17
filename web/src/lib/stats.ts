import type { Stats } from "../api/types";

const CHAT_ROUTES = ["chat", "messages", "responses"] as const;

export interface ChatTotals {
  requests: number;
  failures: number;
}

/** The chat-route totals, excluding console polling and model listings. */
export function chatTotals(stats: Stats): ChatTotals {
  let requests = 0;
  let failures = 0;
  for (const route of CHAT_ROUTES) {
    const tally = stats.routes[route];
    if (!tally) {
      continue;
    }
    requests += tally.requests;
    failures += tally.failures;
  }
  return { requests, failures };
}

export interface TokenTotals {
  promptTokens: number;
  completionTokens: number;
}

/** Token counts reported across every model since the process started. */
export function tokenTotals(stats: Stats): TokenTotals {
  let promptTokens = 0;
  let completionTokens = 0;
  for (const tally of Object.values(stats.models)) {
    promptTokens += tally.promptTokens;
    completionTokens += tally.completionTokens;
  }
  return { promptTokens, completionTokens };
}

export interface ModelUsage {
  model: string;
  requests: number;
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
}

/** The busiest models first, by total tokens, then requests, then name. */
export function topModels(stats: Stats, limit = 4): ModelUsage[] {
  return Object.entries(stats.models)
    .map(([model, tally]) => ({
      model,
      requests: tally.requests,
      promptTokens: tally.promptTokens,
      completionTokens: tally.completionTokens,
      totalTokens: tally.promptTokens + tally.completionTokens,
    }))
    .sort(
      (left, right) =>
        right.totalTokens - left.totalTokens ||
        right.requests - left.requests ||
        left.model.localeCompare(right.model),
    )
    .slice(0, limit);
}
