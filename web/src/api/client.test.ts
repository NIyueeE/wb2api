import { afterEach, describe, expect, test } from "bun:test";

import {
  ApiError,
  api,
  clearSessionToken,
  sessionToken,
  setSessionExpiredHandler,
  setSessionToken,
} from "./client";

const originalFetch = globalThis.fetch;

afterEach(() => {
  globalThis.fetch = originalFetch;
  setSessionExpiredHandler(null);
  clearSessionToken();
});

function mockFetch(handler: (input: string, init: RequestInit) => Response): void {
  globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) =>
    Promise.resolve().then(() => handler(String(input), init ?? {}))) as typeof fetch;
}

describe("admin API client", () => {
  test("429 responses expose Retry-After seconds from the body or header", async () => {
    mockFetch(
      () =>
        new Response(JSON.stringify({ error: "slow down", retryAfterSecs: 42 }), { status: 429 }),
    );
    const error = await api.accounts().catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).status).toBe(429);
    expect((error as ApiError).retryAfterSecs).toBe(42);

    mockFetch(
      () =>
        new Response(JSON.stringify({ error: "slow down" }), {
          status: 429,
          headers: { "retry-after": "17" },
        }),
    );
    const fromHeader = await api.accounts().catch((caught: unknown) => caught);
    expect((fromHeader as ApiError).retryAfterSecs).toBe(17);
  });

  test("a 401 on an ordinary admin call clears the session and notifies the gate", async () => {
    setSessionToken("session-token");
    let expired = 0;
    setSessionExpiredHandler(() => {
      expired += 1;
    });
    mockFetch(
      () =>
        new Response(JSON.stringify({ error: "missing or invalid admin credential" }), {
          status: 401,
        }),
    );
    const error = await api.accounts().catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    expect(expired).toBe(1);
    expect(sessionToken()).toBeNull();
  });

  test("a 401 from change-password is a form error, not an expired session", async () => {
    setSessionToken("session-token");
    let expired = 0;
    setSessionExpiredHandler(() => {
      expired += 1;
    });
    mockFetch(
      () =>
        new Response(JSON.stringify({ error: "the current password is wrong" }), { status: 401 }),
    );
    const error = await api
      .changePassword("wrong", "a-new-password-123")
      .catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    expect(expired).toBe(0);
    expect(sessionToken()).toBe("session-token");
  });

  test("login does not send an existing bearer token and does not expire it on 401", async () => {
    setSessionToken("session-token");
    let seenAuth: string | null = null;
    mockFetch((_url, init) => {
      seenAuth = new Headers(init.headers).get("authorization");
      return new Response(JSON.stringify({ error: "bad password" }), { status: 401 });
    });
    await api.startSession("nope").catch(() => undefined);
    expect(seenAuth).toBeNull();
    expect(sessionToken()).toBe("session-token");
  });

  test("204 answers resolve to undefined", async () => {
    setSessionToken("session-token");
    mockFetch(() => new Response(null, { status: 204 }));
    const value = await api.deleteAccount("uid-1");
    expect(value).toBeUndefined();
  });
});
