// What Rust says about sync (src-tauri/src/sync.rs, sync-core/src/driver.rs), and the words for it.
// No page access here, tested in status.test.ts.

export interface Computer {
  id: string;
  name: string;
  this: boolean;
  /** Milliseconds. */
  seen: number;
  online: boolean;
  signedOut: boolean;
}

export interface SyncStatus {
  phase: "off" | "signing-in" | "first" | "alone" | "waiting" | "number" | "confirm" | "on";
  email: string;
  number: string;
  helper: string;
  computers: Computer[];
  kinds: Record<"clip" | "note" | "prompt", boolean>;
  asking: { computer: string; name: string; step: "asked" | "busy" | "number" | "wrong" } | null;
  notice: { code: string; name: string } | null;
  upToDate: boolean;
  syncedAt: number;
  signInAgain: boolean;
  /** Texts that stay on this computer: too long, or no room left. */
  tooLong: number;
  noRoom: number;
}

/** Something to tell once. `bad`: in red. */
export function noticeText(notice: { code: string; name: string }): { text: string; bad: boolean } {
  const name = notice.name || "The other computer";
  const good = (text: string) => ({ text, bad: false });
  const bad = (text: string) => ({ text, bad: true });
  switch (notice.code) {
    case "connected":
      return good(`${name} is connected. Now click Yes on ${name}.`);
    case "other-added":
      return good(`${name} now syncs with your computers. Not yours? Remove it in Settings > Sync.`);
    case "other-removed":
      return good(`${name} was removed from sync.`);
    case "others-changed":
      return good(`Your computers changed: ${name}. Something wrong? Look in Settings > Sync.`);
    case "no-connection":
      return bad("Sync can't be reached. Check your internet and try again.");
    case "sign-in-stopped":
      return bad("The sign-in took too long. Try again.");
    case "sign-in-failed":
      return bad("The sign-in did not work. Try again.");
    case "sign-in-once-more":
      return bad("The connection was not finished. Sign in once more.");
    case "sign-in-fresh":
      return bad("To start again, sign in once more first.");
    case "too-many-computers":
      return bad("You have 10 computers already. Remove one first.");
    case "not-let-in":
      return bad("The other computer said no, or it took too long.");
    case "wrong-number":
      return bad("Wrong number three times, so nothing was shared. Ask again on the new computer.");
    case "too-many-tries":
      return bad("Too many tries. Wait an hour, then ask again.");
    case "removed":
    case "started-again":
      return bad("This computer no longer syncs: it was removed, or sync was started again on another one. Everything on it is still here.");
    case "signed-out":
      return bad("You were signed out of sync. Sign in again.");
    default:
      return bad("Something went wrong with sync. HL Desk tries again by itself.");
  }
}

/** "just now", "5 minutes ago", "3 hours ago", "2 days ago". */
export function ago(ms: number, now = Date.now()): string {
  const minutes = Math.floor((now - ms) / 60_000);
  const say = (n: number, unit: string) => `${n} ${unit}${n === 1 ? "" : "s"} ago`;
  if (minutes < 1) return "just now";
  if (minutes < 60) return say(minutes, "minute");
  if (minutes < 48 * 60) return say(Math.floor(minutes / 60), "hour");
  return say(Math.floor(minutes / 1440), "day");
}

/** The line beside the heading while sync is on. */
export function stateText(s: SyncStatus, now = Date.now()): { text: string; bad: boolean } {
  if (s.signInAgain) return { text: "Sign in again", bad: true };
  if (s.noRoom) return { text: "Your sync space is full", bad: true };
  if (s.upToDate && s.tooLong) return { text: `${s.tooLong} too long to sync`, bad: true };
  if (s.upToDate) return { text: "Up to date", bad: false };
  // A short cut is nothing to report.
  if (s.syncedAt && now - s.syncedAt < 5 * 60_000) return { text: "Syncing…", bad: false };
  return s.syncedAt ? { text: `Last synced ${ago(s.syncedAt, now)}`, bad: true } : { text: "Not synced yet", bad: false };
}

export function computerText(c: Computer, now = Date.now()): string {
  if (c.this) return "This computer";
  if (c.signedOut) return "Signed out";
  return c.online ? "Online" : `Last seen ${ago(c.seen, now)}`;
}

/** The names of the computers that could help: "MacBook Pro or Office PC". */
export function helpers(s: SyncStatus): string {
  const names = s.computers.filter((c) => !c.this && !c.signedOut).map((c) => c.name);
  return names.length ? names.join(" or ") : "your other computer";
}

/** "482913" is easier to read as "482 913". */
export const spaced = (number: string) => number.replace(/^(\d{3})(\d{3})$/, "$1 $2");
