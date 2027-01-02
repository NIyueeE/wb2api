import { describe, expect, test } from "bun:test";

import {
  modelEntryMatches,
  modelSummary,
  resolveModelSelection,
  savesAsAdvertiseAll,
  serializeModelSelection,
} from "./models";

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

describe("advertised model selection", () => {
  const catalogue = ["glm-5.3", "glm-5.4", "fast-model", "hy4std"];

  test("an exact id or a prefix rule covers catalogue ids the way the backend does", () => {
    expect(modelEntryMatches("glm-5.3", "glm-5.3")).toBe(true);
    expect(modelEntryMatches("glm-5.3", "glm-5.3-flash")).toBe(false);
    expect(modelEntryMatches("glm-5*", "glm-5.4")).toBe(true);
    expect(modelEntryMatches("glm-5*", "fast-model")).toBe(false);
    expect(modelEntryMatches("*", "fast-model")).toBe(true);
  });

  test("a saved list separates current selections from stale entries", () => {
    const resolved = resolveModelSelection(["glm-5*", "fast-model", "hy3", "old*"], catalogue);
    expect(resolved.selected).toEqual(["glm-5.3", "glm-5.4", "fast-model"]);
    expect(resolved.stale).toEqual(["hy3", "old*"]);
    expect(resolved.patterns).toEqual(["glm-5*"]);
  });

  test("saving keeps untouched pattern rules and keeps stale entries only while checked", () => {
    const saved = ["glm-5*", "fast-model", "hy3"];
    const allSelected = ["glm-5.3", "glm-5.4", "fast-model", "hy4std"];
    expect(serializeModelSelection(catalogue, allSelected, saved, ["hy3"])).toEqual([
      "glm-5*",
      "fast-model",
      "hy4std",
      "hy3",
    ]);
    expect(serializeModelSelection(catalogue, allSelected, saved, [])).toEqual([
      "glm-5*",
      "fast-model",
      "hy4std",
    ]);
  });

  test("changing one model under a pattern expands the rule into explicit ids", () => {
    expect(
      serializeModelSelection(catalogue, ["glm-5.3", "fast-model"], ["glm-5*", "fast-model"], []),
    ).toEqual(["glm-5.3", "fast-model"]);
  });

  test("a model covered by a kept pattern is not listed twice", () => {
    expect(serializeModelSelection(catalogue, ["glm-5.3", "glm-5.4"], ["glm-5*"], [])).toEqual([
      "glm-5*",
    ]);
  });

  test("only an already-unrestricted config is saved as advertise-all", () => {
    expect(savesAsAdvertiseAll("all", true)).toBe(true);
    expect(savesAsAdvertiseAll("listed", true)).toBe(false);
    expect(savesAsAdvertiseAll("listed", false)).toBe(false);
    expect(savesAsAdvertiseAll("all", false)).toBe(false);
    expect(savesAsAdvertiseAll(undefined, true)).toBe(false);
  });
});
