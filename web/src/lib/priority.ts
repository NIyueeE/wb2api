/** Operator priority bounds, mirrored from the gateway's clamp. */
export const PRIORITY_MIN = -100;
export const PRIORITY_MAX = 100;

/**
 * Orders accounts for the priority view: highest priority first, preserving
 * the caller's order inside a tie so polling does not jitter equal accounts.
 */
export function sortAccountsByPriority<T extends { priority: number }>(
  accounts: readonly T[],
): T[] {
  return accounts
    .map((account, index) => ({ account, index }))
    .sort(
      (left, right) => right.account.priority - left.account.priority || left.index - right.index,
    )
    .map(({ account }) => account);
}

/**
 * Maps a top-to-bottom block order to distinct integer priorities. The top
 * block gets +100 and the bottom -100 (one account is neutral at 0). Up to 201
 * accounts receive distinct values; beyond that the endpoints still hold and
 * neighbours share a band, matching the gateway's integer range.
 */
export function prioritiesForOrder(count: number): number[] {
  if (count <= 0) {
    return [];
  }
  if (count === 1) {
    return [0];
  }
  const span = PRIORITY_MAX - PRIORITY_MIN;
  return Array.from({ length: count }, (_, index) =>
    Math.round(PRIORITY_MAX - (span * index) / (count - 1)),
  );
}

/**
 * Moves `dragUid` before or after `targetUid`. Returns null when either account
 * is missing or both name the same account; otherwise a new array is returned
 * (which may be order-identical when the block is already at that edge).
 */
export function moveAccountByUid<T extends { uid: string }>(
  accounts: readonly T[],
  dragUid: string,
  targetUid: string,
  after: boolean,
): T[] | null {
  if (dragUid === targetUid) {
    return null;
  }
  const from = accounts.findIndex((account) => account.uid === dragUid);
  const dragged = accounts[from];
  if (from < 0 || dragged === undefined) {
    return null;
  }
  const rest = [...accounts.slice(0, from), ...accounts.slice(from + 1)];
  const targetIndex = rest.findIndex((account) => account.uid === targetUid);
  if (targetIndex < 0) {
    return null;
  }
  const insertAt = after ? targetIndex + 1 : targetIndex;
  return [...rest.slice(0, insertAt), dragged, ...rest.slice(insertAt)];
}

/**
 * Moves one account by a signed number of positions for keyboard reordering.
 * Returns null for an unknown account, a zero step, or an out-of-range move.
 */
export function moveAccountBySteps<T extends { uid: string }>(
  accounts: readonly T[],
  uid: string,
  delta: number,
): T[] | null {
  const from = accounts.findIndex((account) => account.uid === uid);
  const to = from + delta;
  if (from < 0 || delta === 0 || to < 0 || to >= accounts.length) {
    return null;
  }
  const moved = accounts[from];
  if (moved === undefined) {
    return null;
  }
  const next = [...accounts];
  next.splice(from, 1);
  next.splice(to, 0, moved);
  return next;
}
