import type {
  AccountSummary,
  ApiKeyCreated,
  ApiKeysResponse,
  CancelLoginResponse,
  ClearThrottlesResponse,
  Config,
  CreditsDetail,
  CreditsSummary,
  LoginPollResponse,
  LoginStarted,
  LogsResponse,
  ModelsConfig,
  ModelsResponse,
  PasswordChangeResponse,
  PendingLoginsResponse,
  PoolMode,
  PoolPatchResponse,
  PoolStatus,
  QuotasResponse,
  RefreshAccountResponse,
  RefreshAccountsResponse,
  SessionStartResponse,
  SessionStatusResponse,
  Settings,
  Stats,
  ThrottlesResponse,
  WelfareResponse,
} from "./types";

const SESSION_KEY = "wb2api.session";

let tokenCache: string | null = null;
let sessionExpiredHandler: (() => void) | null = null;

/** Reads the token from the chosen browser store. */
function readSessionToken(): string | null {
  try {
    const tab = sessionStorage.getItem(SESSION_KEY);
    if (tab) {
      return tab;
    }
  } catch {
    // Storage can be disabled; try the remembered store below.
  }
  try {
    return localStorage.getItem(SESSION_KEY);
  } catch {
    return null;
  }
}

/** The session token: in memory, mirrored to the browser's chosen store. */
export function sessionToken(): string | null {
  if (tokenCache === null) {
    tokenCache = readSessionToken();
  }
  return tokenCache;
}

/**
 * Keeps a session token for this tab, or in localStorage when the operator
 * chose to remember this browser. A null token always clears both stores.
 */
export function setSessionToken(token: string | null, remember = false): void {
  tokenCache = token;
  try {
    if (token === null) {
      sessionStorage.removeItem(SESSION_KEY);
      localStorage.removeItem(SESSION_KEY);
    } else if (remember) {
      sessionStorage.removeItem(SESSION_KEY);
      localStorage.setItem(SESSION_KEY, token);
    } else {
      localStorage.removeItem(SESSION_KEY);
      sessionStorage.setItem(SESSION_KEY, token);
    }
  } catch {
    // The token still lives in memory for this tab when storage is disabled.
  }
}

export function clearSessionToken(): void {
  setSessionToken(null);
}

export function setSessionExpiredHandler(handler: (() => void) | null): void {
  sessionExpiredHandler = handler;
}

export class ApiError extends Error {
  readonly status: number;
  readonly detail: string;
  readonly retryAfterSecs?: number;

  constructor(status: number, detail: string, retryAfterSecs?: number) {
    super(detail || `HTTP ${status}`);
    this.name = "ApiError";
    this.status = status;
    this.detail = detail;
    this.retryAfterSecs = retryAfterSecs;
  }
}

interface RequestOptions {
  method?: string;
  body?: unknown;
  /** "expire" (default) clears the session on a 401; "none" leaves it alone. */
  unauthorized?: "expire" | "none";
  /** False for login, which must not send an existing bearer token. */
  auth?: boolean;
  signal?: AbortSignal;
}

function jsonObject(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function parseRetryAfter(headers: Headers, payload: Record<string, unknown>): number | undefined {
  const fromBody = payload.retryAfterSecs;
  if (typeof fromBody === "number" && Number.isFinite(fromBody) && fromBody > 0) {
    return Math.ceil(fromBody);
  }
  const raw = headers.get("retry-after");
  if (raw) {
    const parsed = Number(raw);
    if (Number.isFinite(parsed) && parsed > 0) {
      return Math.ceil(parsed);
    }
  }
  return undefined;
}

async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const headers: Record<string, string> = { Accept: "application/json" };
  if (options.body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  const useAuth = options.auth !== false;
  const token = useAuth ? sessionToken() : null;
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }

  let response: Response;
  try {
    response = await fetch(path, {
      method: options.method ?? "GET",
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      cache: "no-store",
      credentials: "omit",
      signal: options.signal,
    });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") {
      throw error;
    }
    throw new ApiError(0, "network error");
  }

  const text = await response.text();
  let parsed: unknown;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = undefined;
    }
  }
  const payload = jsonObject(parsed);

  if (!response.ok) {
    const detail =
      (typeof payload.error === "string" && payload.error) ||
      text.trim() ||
      response.statusText ||
      `HTTP ${response.status}`;
    const retryAfterSecs = parseRetryAfter(response.headers, payload);
    if (response.status === 401 && useAuth && options.unauthorized !== "none") {
      // Only the session that produced this request may be expired. A late
      // 401 from an old request must not clear a token minted since then (for
      // example after signing out and back in while the call was in flight).
      if (token !== null && sessionToken() === token) {
        clearSessionToken();
        sessionExpiredHandler?.();
      }
    }
    throw new ApiError(response.status, detail, retryAfterSecs);
  }

  if (response.status === 204) {
    return undefined as T;
  }
  return parsed as T;
}

function query(params: Record<string, string | number | undefined>): string {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== "") {
      search.set(key, String(value));
    }
  }
  const text = search.toString();
  return text ? `?${text}` : "";
}

/** The admin API, typed just enough for the console's calls. */
export const api = {
  startSession(password: string): Promise<SessionStartResponse> {
    return request<SessionStartResponse>("/admin/session", {
      method: "POST",
      body: { password },
      auth: false,
      unauthorized: "none",
    });
  },
  sessionStatus(): Promise<SessionStatusResponse> {
    return request<SessionStatusResponse>("/admin/session", { unauthorized: "none" });
  },
  revokeSession(): Promise<unknown> {
    return request<unknown>("/admin/session", {
      method: "DELETE",
      unauthorized: "none",
    });
  },
  changePassword(current: string, next: string): Promise<PasswordChangeResponse> {
    return request<PasswordChangeResponse>("/admin/password", {
      method: "POST",
      body: { current, new: next },
      unauthorized: "none",
    });
  },

  config(signal?: AbortSignal): Promise<Config> {
    return request<Config>("/admin/config", { signal });
  },
  accounts(signal?: AbortSignal): Promise<{ data: AccountSummary[] }> {
    return request<{ data: AccountSummary[] }>("/admin/accounts", { signal });
  },
  patchAccount(
    uid: string,
    patch: { enabled?: boolean; tasksEnabled?: boolean; priority?: number },
  ): Promise<AccountSummary> {
    return request<AccountSummary>(`/admin/accounts/${encodeURIComponent(uid)}`, {
      method: "PATCH",
      body: patch,
    });
  },
  deleteAccount(uid: string): Promise<void> {
    return request<void>(`/admin/accounts/${encodeURIComponent(uid)}`, {
      method: "DELETE",
    });
  },
  importAccount(payload: unknown): Promise<AccountSummary> {
    return request<AccountSummary>("/admin/accounts", {
      method: "POST",
      body: payload,
    });
  },
  refreshAccount(uid: string): Promise<RefreshAccountResponse> {
    return request<RefreshAccountResponse>(`/admin/accounts/${encodeURIComponent(uid)}/refresh`, {
      method: "POST",
    });
  },
  refreshAccounts(): Promise<RefreshAccountsResponse> {
    return request<RefreshAccountsResponse>("/admin/accounts/refresh", {
      method: "POST",
    });
  },

  pendingLogins(signal?: AbortSignal): Promise<PendingLoginsResponse> {
    return request<PendingLoginsResponse>("/admin/login", { signal });
  },
  startLogin(uid?: string): Promise<LoginStarted> {
    return request<LoginStarted>("/admin/login", {
      method: "POST",
      body: uid ? { uid } : {},
    });
  },
  loginStatus(state: string, signal?: AbortSignal): Promise<LoginPollResponse> {
    return request<LoginPollResponse>(`/admin/login/${encodeURIComponent(state)}`, {
      signal,
    });
  },
  cancelLogin(state: string): Promise<CancelLoginResponse> {
    return request<CancelLoginResponse>(`/admin/login/${encodeURIComponent(state)}`, {
      method: "DELETE",
    });
  },

  credits(signal?: AbortSignal): Promise<CreditsSummary> {
    return request<CreditsSummary>("/admin/credits", { signal });
  },
  refreshCredits(): Promise<CreditsSummary> {
    return request<CreditsSummary>("/admin/credits", { method: "POST" });
  },
  creditDetail(uid: string, refresh = false, signal?: AbortSignal): Promise<CreditsDetail> {
    return request<CreditsDetail>(
      `/admin/credits/${encodeURIComponent(uid)}${refresh ? "?refresh=1" : ""}`,
      { signal },
    );
  },

  settings(signal?: AbortSignal): Promise<Settings> {
    return request<Settings>("/admin/settings", { signal });
  },
  patchSettings(patch: Partial<Settings>): Promise<Settings> {
    return request<Settings>("/admin/settings", { method: "PATCH", body: patch });
  },
  pool(signal?: AbortSignal): Promise<PoolStatus> {
    return request<PoolStatus>("/admin/pool", { signal });
  },
  patchPool(patch: {
    mode?: PoolMode;
    clearAffinity?: boolean;
    clearRestrictionHold?: boolean;
  }): Promise<PoolPatchResponse> {
    return request<PoolPatchResponse>("/admin/pool", { method: "PATCH", body: patch });
  },

  apiKeys(signal?: AbortSignal): Promise<ApiKeysResponse> {
    return request<ApiKeysResponse>("/admin/api-keys", { signal });
  },
  createApiKey(name: string): Promise<ApiKeyCreated> {
    return request<ApiKeyCreated>("/admin/api-keys", {
      method: "POST",
      body: { name },
    });
  },
  revokeApiKey(id: string): Promise<unknown> {
    return request<unknown>(`/admin/api-keys/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  },

  modelsConfig(signal?: AbortSignal): Promise<ModelsConfig> {
    return request<ModelsConfig>("/admin/models-config", { signal });
  },
  models(signal?: AbortSignal): Promise<ModelsResponse> {
    return request<ModelsResponse>("/admin/models", { signal });
  },
  saveModels(models: string[]): Promise<ModelsConfig> {
    return request<ModelsConfig>("/admin/models-config", {
      method: "POST",
      body: { models },
    });
  },
  showAllModels(): Promise<ModelsConfig> {
    return request<ModelsConfig>("/admin/models-config", { method: "DELETE" });
  },

  welfare(body: { uid?: string; claim?: boolean; routine?: string }): Promise<WelfareResponse> {
    return request<WelfareResponse>("/admin/welfare", { method: "POST", body });
  },

  logs(since?: number, signal?: AbortSignal): Promise<LogsResponse> {
    const suffix = query({ since, limit: 500 });
    return request<LogsResponse>(`/admin/logs${suffix}`, { signal });
  },
  stats(signal?: AbortSignal): Promise<Stats> {
    return request<Stats>("/admin/stats", { signal });
  },
  throttles(signal?: AbortSignal): Promise<ThrottlesResponse> {
    return request<ThrottlesResponse>("/admin/throttles", { signal });
  },
  clearThrottles(): Promise<ClearThrottlesResponse> {
    return request<ClearThrottlesResponse>("/admin/throttles", { method: "DELETE" });
  },
  quotas(signal?: AbortSignal): Promise<QuotasResponse> {
    return request<QuotasResponse>("/admin/quotas", { signal });
  },
};
