const GB = 1024 ** 3;
const MB = 1024 ** 2;

/** "2.6 GB" or "740 MB", matching how the Rust side words sizes. */
export function formatBytes(n: number): string {
  if (n <= 0) return "0 MB";
  if (n >= GB) return `${(n / GB).toFixed(1)} GB`;
  return `${String(Math.max(1, Math.ceil(n / MB)))} MB`;
}

/** "8.4 MB/s"; whole numbers from 10 up. */
export function formatSpeed(bytesPerSec: number): string {
  const mb = bytesPerSec / MB;
  if (mb >= 10) return `${String(Math.round(mb))} MB/s`;
  if (mb >= 0.1) return `${mb.toFixed(1)} MB/s`;
  return `${String(Math.max(1, Math.round(bytesPerSec / 1024)))} KB/s`;
}

/** "About 3 minutes left", or null while the speed is not known yet. */
export function formatTimeLeft(remaining: number, bytesPerSec: number): string | null {
  if (bytesPerSec <= 0) return null;
  const secs = remaining / bytesPerSec;
  if (secs < 60) return "Less than a minute left";
  const mins = Math.round(secs / 60);
  if (mins < 60) return `About ${String(mins)} ${mins === 1 ? "minute" : "minutes"} left`;
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  const hours = `${String(h)} ${h === 1 ? "hour" : "hours"}`;
  return m === 0
    ? `About ${hours} left`
    : `About ${hours} ${String(m)} ${m === 1 ? "minute" : "minutes"} left`;
}

/** Tokens are roughly three quarters of a word in English text. */
export function wordsPerSecond(tokensPerSec: number): number {
  return Math.max(1, Math.round(tokensPerSec * 0.75));
}
