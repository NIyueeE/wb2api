import type { PoolMode } from "../api/types";

export type Lang = "zh" | "en";

const LOCALES: Record<Lang, string> = { zh: "zh-CN", en: "en-US" };
const BEIJING = "Asia/Shanghai";

// Formatters are reused across calls: the console re-renders on a one-second
// clock, and constructing an Intl formatter per cell per tick adds up.
const NUMBER_FORMATS = new Map<string, Intl.NumberFormat>();
const DATE_FORMATS = new Map<string, Intl.DateTimeFormat>();

type BeijingForm = "short" | "full" | "time" | "date";

const BEIJING_OPTIONS: Record<BeijingForm, Intl.DateTimeFormatOptions> = {
  short: {
    timeZone: BEIJING,
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  },
  full: {
    timeZone: BEIJING,
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  },
  time: {
    timeZone: BEIJING,
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  },
  date: {
    timeZone: BEIJING,
    year: "numeric",
    month: "short",
    day: "numeric",
  },
};

const DAY_FORMAT = new Intl.DateTimeFormat("en-CA", {
  timeZone: BEIJING,
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
});

function numberFormat(lang: Lang, digits: number): Intl.NumberFormat {
  const key = `${lang}:${digits}`;
  const cached = NUMBER_FORMATS.get(key);
  if (cached) {
    return cached;
  }
  const format = new Intl.NumberFormat(LOCALES[lang], {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
  NUMBER_FORMATS.set(key, format);
  return format;
}

function beijingFormat(lang: Lang, form: BeijingForm): Intl.DateTimeFormat {
  const key = `${lang}:${form}`;
  const cached = DATE_FORMATS.get(key);
  if (cached) {
    return cached;
  }
  const format = new Intl.DateTimeFormat(LOCALES[lang], BEIJING_OPTIONS[form]);
  DATE_FORMATS.set(key, format);
  return format;
}

function validEpoch(epochSecs: number | null | undefined): Date | null {
  if (typeof epochSecs !== "number" || !Number.isFinite(epochSecs) || epochSecs <= 0) {
    return null;
  }
  return new Date(epochSecs * 1000);
}

export function formatNumber(value: number, lang: Lang, digits = 2): string {
  return numberFormat(lang, digits).format(value);
}

/** Formats a token limit compactly, e.g. 1,000,000 as `1M` and 128,000 as `128K`. */
export function formatTokenCount(value: number | null | undefined): string {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
    return "—";
  }
  if (value >= 1_000_000) {
    return `${shortScale(value / 1_000_000)}M`;
  }
  if (value >= 1_000) {
    return `${Math.round(value / 1_000)}K`;
  }
  return String(Math.round(value));
}

function shortScale(value: number): string {
  if (value >= 100) {
    return String(Math.round(value));
  }
  const rounded = Math.round(value * 10) / 10;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1);
}

export function formatBeijingShort(epochSecs: number | null | undefined, lang: Lang): string {
  const date = validEpoch(epochSecs);
  if (!date) {
    return "—";
  }
  return beijingFormat(lang, "short").format(date);
}

export function formatBeijingFull(epochSecs: number | null | undefined, lang: Lang): string {
  const date = validEpoch(epochSecs);
  if (!date) {
    return "—";
  }
  return beijingFormat(lang, "full").format(date);
}

export function formatBeijingTime(epochSecs: number | null | undefined, lang: Lang): string {
  const date = validEpoch(epochSecs);
  if (!date) {
    return "—";
  }
  return beijingFormat(lang, "time").format(date);
}

export function formatBeijingDate(epochSecs: number | null | undefined, lang: Lang): string {
  const date = validEpoch(epochSecs);
  if (!date) {
    return "—";
  }
  return beijingFormat(lang, "date").format(date);
}

/** The current Beijing calendar day as `YYYY-MM-DD`, matching the scheduler. */
export function beijingDayString(at: Date = new Date()): string {
  const parts = DAY_FORMAT.formatToParts(at);
  const pick = (type: Intl.DateTimeFormatPartTypes): string =>
    parts.find((part) => part.type === type)?.value ?? "";
  return `${pick("year")}-${pick("month")}-${pick("day")}`;
}

export function formatUptime(seconds: number, lang: Lang): string {
  if (!Number.isFinite(seconds) || seconds < 0) {
    return "—";
  }
  const total = Math.floor(seconds);
  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (lang === "zh") {
    if (days > 0) {
      return `${days} 天 ${hours} 小时`;
    }
    if (hours > 0) {
      return `${hours} 小时 ${minutes} 分`;
    }
    if (minutes > 0) {
      return `${minutes} 分 ${secs} 秒`;
    }
    return `${secs} 秒`;
  }
  if (days > 0) {
    return `${days}d ${hours}h`;
  }
  if (hours > 0) {
    return `${hours}h ${minutes}m`;
  }
  if (minutes > 0) {
    return `${minutes}m ${secs}s`;
  }
  return `${secs}s`;
}

/**
 * Formats a remaining wait so a live countdown stays readable: the largest
 * present unit is followed by every smaller unit down to seconds, so the text
 * visibly ticks each second. Non-finite and negative inputs clamp to zero.
 */
export function formatRemaining(seconds: number, lang: Lang): string {
  const total = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (lang === "zh") {
    const parts: string[] = [];
    if (days > 0) {
      parts.push(`${days} 天`);
    }
    if (days > 0 || hours > 0) {
      parts.push(`${hours} 小时`);
    }
    if (days > 0 || hours > 0 || minutes > 0) {
      parts.push(`${minutes} 分`);
    }
    parts.push(`${secs} 秒`);
    return parts.join(" ");
  }
  const parts: string[] = [];
  if (days > 0) {
    parts.push(`${days}d`);
  }
  if (days > 0 || hours > 0) {
    parts.push(`${hours}h`);
  }
  if (days > 0 || hours > 0 || minutes > 0) {
    parts.push(`${minutes}m`);
  }
  parts.push(`${secs}s`);
  return parts.join(" ");
}

export function shortUid(uid: string): string {
  if (uid.length <= 14) {
    return uid;
  }
  return `${uid.slice(0, 8)}…${uid.slice(-4)}`;
}

export function poolModeLabel(mode: PoolMode, lang: Lang): string {
  if (mode === "auto") {
    return lang === "zh" ? "自动" : "Auto";
  }
  return lang === "zh" ? "手动" : "Manual";
}
