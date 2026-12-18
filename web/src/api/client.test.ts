import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test";

import {
  ApiError,
  api,
  clearSessionToken,
  sessionToken,
  setSessionExpiredHandler,
  setSessionToken,
} from "./client";

const originalFetch = globalThis.fetch;
const SESSION_STORAGE_KEY = "wb2api.session";

function memoryStorage(): Storage {
  const values = new Map<string, string>();
  return {
    get length() {
      return values.size;
    },
    clear: () => values.clear(),
    getItem: (key) => values.get(key) ?? null,
    key: (index) => [...values.keys()][index] ?? null,
    removeItem: (key) => values.delete(key),
    setItem: (key, value) => values.set(key, value),
  };
}

function installStorage(name: "localStorage" | "sessionStorage", value: Storage): void {
  Object.defineProperty(globalThis, name, { value, configurable: true });
}

beforeEach(() => {
  installStorage("sessionStorage", memoryStorage());
  installStorage("localStorage", memoryStorage());
});

afterAll(() => {
  Reflect.deleteProperty(globalThis, "sessionStorage");
  Reflect.deleteProperty(globalThis, "localStorage");
});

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

  test("a late 401 from an old token does not clear a newer session", async () => {
    setSessionToken("old-token");
    let expired = 0;
    setSessionExpiredHandler(() => {
      expired += 1;
    });
    mockFetch(() => {
      // Simulate a sign-out and fresh sign-in while the old call was in flight.
      setSessionToken("new-token");
      return new Response(JSON.stringify({ error: "missing or invalid admin credential" }), {
        status: 401,
      });
    });
    const error = await api.accounts().catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    expect(expired).toBe(0);
    expect(sessionToken()).toBe("new-token");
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

  test("a remembered session lives in localStorage and a tab session does not", () => {
    setSessionToken("tab-token");
    expect(sessionStorage.getItem(SESSION_STORAGE_KEY)).toBe("tab-token");
    expect(localStorage.getItem(SESSION_STORAGE_KEY)).toBeNull();

    setSessionToken("remembered-token", true);
    expect(localStorage.getItem(SESSION_STORAGE_KEY)).toBe("remembered-token");
    expect(sessionStorage.getItem(SESSION_STORAGE_KEY)).toBeNull();
  });

  test("clearing the session removes both stores", () => {
    setSessionToken("remembered-token", true);
    clearSessionToken();
    expect(sessionStorage.getItem(SESSION_STORAGE_KEY)).toBeNull();
    expect(localStorage.getItem(SESSION_STORAGE_KEY)).toBeNull();
  });

  test("the tab store wins and a remembered token can reload", () => {
    clearSessionToken();
    localStorage.setItem(SESSION_STORAGE_KEY, "from-local");
    expect(sessionToken()).toBe("from-local");

    clearSessionToken();
    localStorage.setItem(SESSION_STORAGE_KEY, "remembered");
    sessionStorage.setItem(SESSION_STORAGE_KEY, "for-this-tab");
    expect(sessionToken()).toBe("for-this-tab");
  });
});
