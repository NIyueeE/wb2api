import { describe, expect, test } from "bun:test";

import { en, type TranslationKey, zh } from "./messages";

function placeholders(text: string): string[] {
  return [...text.matchAll(/\{(\w+)\}/g)]
    .map((match) => match[1] ?? "")
    .sort((a, b) => a.localeCompare(b));
}

describe("message dictionaries", () => {
  test("both locales carry the exact same key set", () => {
    expect(Object.keys(en).sort((a, b) => a.localeCompare(b))).toEqual(
      Object.keys(zh).sort((a, b) => a.localeCompare(b)),
    );
  });

  test("no translation is empty and placeholders match across locales", () => {
    for (const key of Object.keys(zh) as TranslationKey[]) {
      expect(zh[key].trim().length).toBeGreaterThan(0);
      expect(en[key].trim().length).toBeGreaterThan(0);
      expect(placeholders(en[key])).toEqual(placeholders(zh[key]));
    }
  });

  test("every routine and account-state key exists for both languages", () => {
    const routines = ["checkin", "activity", "growth", "travel", "box", "butler"];
    for (const routine of routines) {
      expect(zh[`routine.${routine}` as TranslationKey].length).toBeGreaterThan(0);
      expect(en[`routine.${routine}` as TranslationKey].length).toBeGreaterThan(0);
    }
    const states = [
      "ready",
      "disabled",
      "loginExpired",
      "tokenExpired",
      "restricted",
      "cooling",
      "unknown",
    ];
    for (const state of states) {
      expect(zh[`accounts.state.${state}` as TranslationKey].length).toBeGreaterThan(0);
      expect(en[`accounts.state.${state}` as TranslationKey].length).toBeGreaterThan(0);
    }
  });
});
