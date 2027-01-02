import { ApiError } from "../api/client";

/** The human-readable detail of an unknown thrown value. */
export function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message) {
    return error.message;
  }
  return String(error);
}

/**
 * Whether a login-status poll failure is worth retrying.
 *
 * Transport failures (status 0) and upstream 5xx answers are transient; a 4xx
 * answer (for example 401/404) means the flow itself is gone and polling must
 * stop so the operator can restart it.
 */
export function isTransientPollError(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 0 || error.status >= 500);
}
