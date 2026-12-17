import { describe, expect, test } from "bun:test";

import {
  moveAccountBySteps,
  moveAccountByUid,
  PRIORITY_MAX,
  PRIORITY_MIN,
  prioritiesForOrder,
  sortAccountsByPriority,
} from "./priority";

describe("priority ordering helpers", () => {
  test("sorts highest priority first and keeps ties stable", () => {
    const accounts = [
      { uid: "low", priority: -10 },
      { uid: "first-zero", priority: 0 },
      { uid: "high", priority: 50 },
      { uid: "second-zero", priority: 0 },
    ];
    expect(sortAccountsByPriority(accounts).map((account) => account.uid)).toEqual([
      "high",
      "first-zero",
      "second-zero",
      "low",
    ]);
  });

  test("maps the block order to descending integer priorities", () => {
    expect(prioritiesForOrder(0)).toEqual([]);
    expect(prioritiesForOrder(1)).toEqual([0]);
    expect(prioritiesForOrder(2)).toEqual([PRIORITY_MAX, PRIORITY_MIN]);
    expect(prioritiesForOrder(3)).toEqual([100, 0, -100]);
    expect(prioritiesForOrder(4)).toEqual([100, 33, -33, -100]);
  });

  test("uses every integer for the maximum distinct account count", () => {
    const values = prioritiesForOrder(201);
    expect(values[0]).toBe(PRIORITY_MAX);
    expect(values[200]).toBe(PRIORITY_MIN);
    expect(new Set(values).size).toBe(201);
  });

  test("drops a dragged block before or after its target", () => {
    const accounts = [
      { uid: "a", priority: 0 },
      { uid: "b", priority: 0 },
      { uid: "c", priority: 0 },
    ];
    expect(moveAccountByUid(accounts, "a", "c", true)?.map((item) => item.uid)).toEqual([
      "b",
      "c",
      "a",
    ]);
    expect(moveAccountByUid(accounts, "c", "a", false)?.map((item) => item.uid)).toEqual([
      "c",
      "a",
      "b",
    ]);
    expect(moveAccountByUid(accounts, "b", "c", false)?.map((item) => item.uid)).toEqual([
      "a",
      "b",
      "c",
    ]);
    expect(moveAccountByUid(accounts, "a", "missing", true)).toBeNull();
    expect(moveAccountByUid(accounts, "missing", "a", false)).toBeNull();
    expect(moveAccountByUid(accounts, "a", "a", false)).toBeNull();
  });

  test("moves by keyboard steps and refuses invalid moves", () => {
    const accounts = [{ uid: "a" }, { uid: "b" }, { uid: "c" }];
    expect(moveAccountBySteps(accounts, "c", -1)?.map((item) => item.uid)).toEqual(["a", "c", "b"]);
    expect(moveAccountBySteps(accounts, "a", 1)?.map((item) => item.uid)).toEqual(["b", "a", "c"]);
    expect(moveAccountBySteps(accounts, "a", -1)).toBeNull();
    expect(moveAccountBySteps(accounts, "c", 1)).toBeNull();
    expect(moveAccountBySteps(accounts, "a", 0)).toBeNull();
    expect(moveAccountBySteps(accounts, "missing", 1)).toBeNull();
  });
});
