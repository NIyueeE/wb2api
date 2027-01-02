// Types mirroring the admin API's JSON shapes. Only fields the panel reads are
// declared; the server remains the source of truth for anything absent here.

export type PoolMode = "auto" | "manual";

export type RoutineName = "checkin" | "activity" | "growth" | "travel" | "box" | "butler";

export interface WelfareAttempt {
  lastAt: number;
  failures: number;
  nextAt: number;
}

export interface WelfareProgress {
  day: string;
  done: string[];
  attempts: Record<string, WelfareAttempt>;
}

export type TaskDisposition = "auto" | "desktop" | "manual" | "unknown";

export interface TaskRecord {
  code: string;
  title: string;
  description: string;
  reward: number;
  target: number;
  progress: number;
  status: string;
  taskType: string;
  disposition: TaskDisposition;
  jumpUrl: string;
  validStart: number | null;
  validEnd: number | null;
  locked: boolean;
  present: boolean;
  firstSeenAt: number;
  lastSeenAt: number;
  claimedAt: number | null;
}

export interface TaskScanState {
  lastAt: number;
  lastOk: boolean;
  nextAt: number;
  failures: number;
  lastError: string;
}

export interface TaskLedger {
  entries: TaskRecord[];
  scan: TaskScanState;
}

export interface AccountSummary {
  uid: string;
  nickname: string;
  realm: string;
  product: string;
  enabled: boolean;
  tasksEnabled: boolean;
  personalWelfare: boolean;
  priority: number;
  ready: boolean;
  state: string;
  cooldownUntil: number;
  cooldownSecondsLeft: number;
  restrictedUntil: number;
  restrictedSecondsLeft: number;
  modelCooldowns: ThrottleRow[];
  modelQuotas: QuotaRow[];
  expiresAt: number;
  hasRefreshToken: boolean;
  lastCheckin: string;
  lastActivityReport: string;
  lastError: string;
  source: string;
  welfare: WelfareProgress;
  tasks: TaskLedger;
}

export interface EarliestExpiring {
  name: string;
  packageCode: string;
  remain: number;
  cycleEndTime: string;
  expireTime: string;
  daysLeft: number;
}

export interface CreditPackage {
  name: string;
  packageCode: string;
  productName: string;
  subProductName: string;
  grantReason: string;
  resourceId: string;
  dealName: string;
  createTime: string;
  remain: number;
  used: number;
  size: number;
  unit: string;
  inUsage: boolean;
  autoRenew: boolean;
  cycleStartTime: string;
  cycleEndTime: string;
  expireTime: string;
  daysLeft: number | null;
  isExpired: boolean;
  status: number;
  state: string;
}

export interface CreditRow {
  uid: string;
  nickname: string;
  realm: string;
  enabled: boolean;
  remain: number;
  used: number;
  size: number;
  isPaidUser: boolean;
  enterprise: boolean;
  packages: number;
  earliestExpiring: EarliestExpiring | null;
  updatedAt: number;
  updatedIso: string;
}

export interface CreditsSummary {
  balance: number | null;
  unit: string;
  accounts: number;
  accountsWithCreditData: number;
  updatedAt: number | null;
  updatedIso: string | null;
  data: CreditRow[];
  /** The POST sweep returns immediately when another refresh is already running. */
  busy?: boolean;
}

export interface CreditsDetail {
  ok: boolean;
  uid: string;
  nickname?: string;
  realm?: string;
  product?: string;
  error?: string;
  /** True when this account has never had a credit snapshot taken. */
  neverRefreshed?: boolean;
  /** Operator-facing note explaining an empty detail answer. */
  note?: string;
  credits?: {
    remain: number;
    used: number;
    size: number;
    usedPercent: number;
    remainPercent: number;
    isPaidUser: boolean;
    enterprise: boolean;
    earliestExpiring: EarliestExpiring | null;
    packages: CreditPackage[];
    updatedAt: number;
    updatedIso: string;
  } | null;
}

export interface ApiKeyView {
  id: string;
  name: string;
  preview: string;
  createdAt: number;
}

export interface ApiKeysResponse {
  data: ApiKeyView[];
  managed: number;
  static: number;
  open: boolean;
}

export interface ApiKeyCreated {
  id: string;
  name: string;
  key: string;
  preview: string;
  createdAt: number;
}

export interface Settings {
  models: string[];
  poolMode: PoolMode;
  welfareEnabled: boolean;
}

export interface Config {
  version: string;
  bind: string;
  accountsDir: string;
  accounts: number;
  apiKeys: { open: boolean; static: number; managed: number };
  adminKeys: number;
  corsOrigins: string[];
  maxConcurrentChat: number;
  poolMode: PoolMode;
  welfareEnabled: boolean;
}

export interface RankedAccount {
  uid: string;
  priority: number;
  fundingTier: string;
  expiresAt: number | null;
}

export interface PoolStatus {
  mode: PoolMode;
  modes: PoolMode[];
  sessionBindings: number;
  restrictionHoldSecs: number | null;
  accounts: RankedAccount[];
}

export interface PoolPatchResponse {
  mode: PoolMode;
  changed: boolean;
  affinityCleared: number;
  restrictionHoldCleared: boolean;
  restrictionHoldSecs: number | null;
  sessionBindings: number;
}

export interface PendingLogin {
  state: string;
  authUrl: string;
  realm: string;
  platform: string;
  /** The account a re-login is reconnecting, when one was named. */
  uid?: string | null;
  ageSecs: number;
}

export interface LoginStarted {
  state: string;
  authUrl: string;
  realm: string;
  platform: string;
  /** The account a re-login is reconnecting, when one was named. */
  uid?: string | null;
}

export interface LogLine {
  seq: number;
  at: number;
  iso: string;
  level: string;
  target: string;
  message: string;
}

export interface LogsResponse {
  seq: number;
  lines: LogLine[];
}

export interface RouteTally {
  requests: number;
  failures: number;
  avgMs: number;
}

export interface Stats {
  uptimeSecs: number;
  requests: number;
  failures: number;
  inFlight: number;
  routes: Record<string, RouteTally>;
  models: Record<
    string,
    {
      requests: number;
      promptTokens: number;
      completionTokens: number;
      creditsUsed?: number | null;
    }
  >;
  accounts: Record<
    string,
    {
      requests: number;
      failures: number;
      promptTokens: number;
      completionTokens: number;
      creditsUsed?: number | null;
    }
  >;
}

export interface ThrottleRow {
  uid: string;
  model: string;
  expiresAt: number;
  secondsLeft: number;
}

export interface ThrottlesResponse {
  data: ThrottleRow[];
  count: number;
}

export interface QuotaRow {
  uid: string;
  model: string;
  percent: number;
  resetAt: number;
  resetIso: string;
  secondsLeft: number;
  full: boolean;
}

export interface QuotasResponse {
  data: QuotaRow[];
  count: number;
  full: number;
}

export interface ModelEntry {
  id: string;
  name?: string;
  description?: string;
  isFree?: boolean;
  credits?: string;
  creditMultiplier?: number | null;
  context_length?: number | null;
  max_input_tokens?: number | null;
  max_output_tokens?: number | null;
  max_completion_tokens?: number | null;
  vision?: boolean;
  tool_calls?: boolean;
  reasoning?: boolean;
  supports_vision?: boolean;
  supports_tool_calls?: boolean;
  supports_reasoning?: boolean;
  input_modalities?: string[];
  modalities?: { input?: string[]; output?: string[] };
  architecture?: {
    input_modalities?: string[];
    output_modalities?: string[];
    modality?: string;
  };
  reasoning_efforts?: string[];
  reasoning_fixed_effort?: string;
  reasoning_default_effort?: string;
  reasoning_can_disable?: boolean;
  capabilities?: {
    vision?: boolean;
    tool_calls?: boolean;
    reasoning?: boolean;
  };
}

export interface ModelsResponse {
  realm: string;
  source: string;
  stale?: boolean;
  fetchedAt: number;
  snapshotDate?: string;
  models: ModelEntry[];
  counts: { models: number; priced: number; free: number };
}

export interface ModelsConfig {
  models: string[];
  advertising: "all" | "listed";
  shown: number;
  total: number;
}

export interface WelfareOutcome {
  uid: string;
  ok: boolean;
  completed: string[];
  deferred: string[];
  failed: string[];
  earnedCredit?: number;
  logs?: string[];
  error?: string;
}

export interface WelfareResponse {
  data: WelfareOutcome[];
  routines?: string[];
  note?: string;
}

export interface LoginPollResponse {
  status: "pending" | "completed" | "expired" | "failed";
  account?: AccountSummary;
  reason?: string;
  /** Set with `failed` when the browser approved a different account. */
  mismatch?: boolean;
}

export type AccountStateLabel =
  "ready" | "disabled" | "loginExpired" | "tokenExpired" | "restricted" | "cooling" | "unknown";

export interface SessionStartResponse {
  token: string;
  expiresInSecs: number;
  mustChange: boolean;
}

export interface SessionStatusResponse {
  valid: boolean;
  expiresInSecs: number;
  mustChange: boolean;
}

export interface PasswordChangeResponse {
  ok: boolean;
  warning?: string;
}

export interface PendingLoginsResponse {
  count: number;
  data: PendingLogin[];
}

export interface CancelLoginResponse {
  cancelled: boolean;
}

export interface RefreshAccountsResponse {
  data: Array<{ uid: string; ok: boolean }>;
}

export interface RefreshAccountResponse {
  ok: boolean;
  uid: string;
  expiresAt?: number;
  ready?: boolean;
  error?: string;
  tokenExpired?: boolean;
}

export interface ClearThrottlesResponse {
  lifted: number;
}
