import { describe, expect, test } from "bun:test";

import type { Stats } from "../api/types";
import { accountUsage, chatTotals, tokenTotals, topModels, usageTail } from "./stats";

function stats(overrides: Partial<Stats> = {}): Stats {
  return {
    uptimeSecs: 100,
    requests: 20,
    failures: 2,
    inFlight: 1,
    routes: {},
    models: {},
    accounts: {},
    ...overrides,
  };
}

describe("runtime overview helpers", () => {
  test("chat totals cover the three chat families only", () => {
    const value = stats({
      routes: {
        admin: { requests: 100, failures: 1, avgMs: 1 },
        chat: { requests: 7, failures: 1, avgMs: 100 },
        messages: { requests: 3, failures: 0, avgMs: 80 },
        responses: { requests: 2, failures: 1, avgMs: 200 },
      },
    });
    expect(chatTotals(value)).toEqual({ requests: 12, failures: 2 });
  });

  test("token totals combine prompt and completion counts", () => {
    const value = stats({
      models: {
        one: { requests: 2, promptTokens: 30, completionTokens: 10 },
        two: { requests: 1, promptTokens: 5, completionTokens: 7 },
      },
    });
    expect(tokenTotals(value)).toEqual({ promptTokens: 35, completionTokens: 17 });
  });

  test("top models rank by tokens, then requests, then name", () => {
    const value = stats({
      models: {
        beta: { requests: 2, promptTokens: 100, completionTokens: 20 },
        alpha: { requests: 2, promptTokens: 100, completionTokens: 20 },
        gamma: { requests: 5, promptTokens: 10, completionTokens: 5 },
        delta: { requests: 1, promptTokens: 200, completionTokens: 0 },
      },
    });
    expect(topModels(value, 3).map((row) => row.model)).toEqual(["delta", "alpha", "beta"]);
    expect(topModels(value, 3).map((row) => row.totalTokens)).toEqual([200, 120, 120]);
  });

  test("account usage ranks by reported credits, then requests, with missing last", () => {
    const value = stats({
      accounts: {
        alpha: {
          requests: 2,
          failures: 0,
          promptTokens: 1,
          completionTokens: 1,
          creditsUsed: 9,
        },
        beta: {
          requests: 4,
          failures: 0,
          promptTokens: 1,
          completionTokens: 1,
          creditsUsed: 9,
        },
        gamma: {
          requests: 1,
          failures: 0,
          promptTokens: 1,
          completionTokens: 1,
          creditsUsed: 1.5,
        },
        delta: {
          requests: 3,
          failures: 0,
          promptTokens: 1,
          completionTokens: 1,
          creditsUsed: 0,
        },
        epsilon: {
          requests: 5,
          failures: 0,
          promptTokens: 1,
          completionTokens: 1,
          creditsUsed: null,
        },
      },
    });
    const rows = accountUsage(value);
    expect(rows.map((row) => row.account)).toEqual(["beta", "alpha", "gamma", "delta"]);
    expect(accountUsage(value, 2).map((row) => row.account)).toEqual(["beta", "alpha"]);
    expect(rows[0].creditsUsed).toBe(9);
  });

  test("the rows beyond the overview limit are summed instead of disappearing", () => {
    const value = stats({
      models: {
        one: { requests: 1, promptTokens: 100, completionTokens: 10 },
        two: { requests: 2, promptTokens: 80, completionTokens: 10 },
        three: { requests: 3, promptTokens: 60, completionTokens: 10 },
        four: { requests: 4, promptTokens: 40, completionTokens: 10 },
        five: { requests: 5, promptTokens: 20, completionTokens: 5 },
        six: { requests: 6, promptTokens: 10, completionTokens: 0 },
      },
      accounts: {
        alpha: { requests: 2, failures: 0, promptTokens: 1, completionTokens: 1, creditsUsed: 9 },
        beta: { requests: 4, failures: 0, promptTokens: 1, completionTokens: 1, creditsUsed: 9 },
        gamma: { requests: 1, failures: 0, promptTokens: 1, completionTokens: 1, creditsUsed: 1.5 },
        delta: { requests: 3, failures: 0, promptTokens: 1, completionTokens: 1, creditsUsed: 0 },
        epsilon: {
          requests: 5,
          failures: 0,
          promptTokens: 1,
          completionTokens: 1,
          creditsUsed: null,
        },
      },
    });
    const allModels = topModels(value, Number.MAX_SAFE_INTEGER);
    expect(allModels).toHaveLength(6);
    const modelTail = usageTail(allModels, 4);
    expect(modelTail.count).toBe(2);
    expect(modelTail.requests).toBe(11);
    expect(modelTail.totalTokens).toBe(35);
    const accountTail = usageTail(accountUsage(value, Number.MAX_SAFE_INTEGER), 4);
    expect(accountTail).toEqual({ count: 1, requests: 5, totalTokens: 0 });
  });
});
