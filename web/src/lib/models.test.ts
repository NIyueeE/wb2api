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
      inputs: ["text", "image"],
      reasoningEfforts: [],
      fixedEffort: undefined,
      defaultEffort: undefined,
      canDisableThinking: false,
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
      inputs: ["text"],
      reasoningEfforts: [],
      fixedEffort: undefined,
      defaultEffort: undefined,
      canDisableThinking: false,
    });
  });

  test("reads declared input modalities and the reasoning controls", () => {
    const summary = modelSummary({
      id: "deepseek-v4.1-flash",
      input_modalities: ["text", "image"],
      supports_reasoning: true,
      reasoning_efforts: ["low", "high", "max"],
      reasoning_default_effort: "high",
      reasoning_can_disable: true,
    });
    expect(summary.inputs).toEqual(["text", "image"]);
    expect(summary.reasoningEfforts).toEqual(["low", "high", "max"]);
    expect(summary.defaultEffort).toBe("high");
    expect(summary.fixedEffort).toBeUndefined();
    expect(summary.canDisableThinking).toBe(true);
  });

  test("a bare fixed effort is one pinned level, not a selectable list", () => {
    const summary = modelSummary({
      id: "fast-model",
      supports_reasoning: true,
      reasoning_fixed_effort: "medium",
    });
    expect(summary.reasoningEfforts).toEqual([]);
    expect(summary.fixedEffort).toBe("medium");
    expect(summary.defaultEffort).toBe("medium");
  });

  test("legacy modality shapes fall back to text plus vision", () => {
    const fromModalities = modelSummary({
      id: "m",
      modalities: { input: ["text", "image"] },
    });
    expect(fromModalities.inputs).toEqual(["text", "image"]);
    const fromArchitecture = modelSummary({
      id: "m",
      architecture: { input_modalities: ["text", "image", "image"] },
    });
    expect(fromArchitecture.inputs).toEqual(["text", "image"]);
  });
});
