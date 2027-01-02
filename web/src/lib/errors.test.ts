import { describe, expect, test } from "bun:test";

import { ApiError } from "../api/client";
import { errorMessage, isTransientPollError } from "./errors";

describe("poll error classification", () => {
  test("transport and 5xx failures are retried", () => {
    expect(isTransientPollError(new ApiError(0, "network error"))).toBe(true);
    expect(isTransientPollError(new ApiError(500, "boom"))).toBe(true);
    expect(isTransientPollError(new ApiError(503, "unavailable"))).toBe(true);
  });

  test("4xx answers and non-API errors stop the flow", () => {
    expect(isTransientPollError(new ApiError(401, "unauthorized"))).toBe(false);
    expect(isTransientPollError(new ApiError(404, "gone"))).toBe(false);
    expect(isTransientPollError(new Error("unexpected"))).toBe(false);
    expect(isTransientPollError("nope")).toBe(false);
  });

  test("error messages keep the detail and fall back to the value", () => {
    expect(errorMessage(new ApiError(502, "upstream failed"))).toBe("upstream failed");
    expect(errorMessage("plain")).toBe("plain");
  });
});
