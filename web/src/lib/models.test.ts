import { describe, expect, test } from "bun:test";

import { modelSummary } from "./models";

describe("model catalogue metadata", () => {
  test("reads limits and capabilities from the canonical catalogue fields", () => {
    const summary = modelSummary({
      id: "hy4free",
      context_length: 960_000,
      max_output_tokens: 64_000,
      vision: true,
      supports_tool_calls: true,
      supports_reasoning: true,
    });
    expect(summary).toEqual({
      context: 960_000,
      output: 64_000,
      vision: true,
      tools: true,
      reasoning: true,
    });
  });

  test("falls back to the alternate fields and omits missing limits", () => {
    expect(
      modelSummary({
        id: "old-shape",
        max_input_tokens: 128_000,
        capabilities: { tool_calls: true },
      }),
    ).toEqual({
      context: 128_000,
      output: undefined,
      vision: false,
      tools: true,
      reasoning: false,
    });
  });
});
