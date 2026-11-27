export type DateLabel = "Today" | "Yesterday" | "Previous 7 days" | "Earlier";

export interface DateGroup<T> {
  label: DateLabel;
  items: T[];
}

const ORDER: DateLabel[] = ["Today", "Yesterday", "Previous 7 days", "Earlier"];

function startOfDay(t: number): number {
  const d = new Date(t);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Calendar days between two times, in local time (DST-safe). */
function daysBetween(earlier: number, later: number): number {
  const a = new Date(startOfDay(earlier));
  const b = new Date(startOfDay(later));
  const utc = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
  return Math.round((utc(b) - utc(a)) / 86_400_000);
}

function labelFor(updatedAt: number, now: number): DateLabel {
  const days = daysBetween(updatedAt, now);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days <= 7) return "Previous 7 days";
  return "Earlier";
}

/**
 * Splits pages into date groups by when they last changed, in local calendar
 * days. Empty groups are left out; items keep their order inside a group.
 */
export function groupByDate<T extends { updatedAt: number }>(
  items: T[],
  now: Date | number,
): DateGroup<T>[] {
  const nowMs = typeof now === "number" ? now : now.getTime();
  const buckets = new Map<DateLabel, T[]>();
  for (const item of items) {
    const label = labelFor(item.updatedAt, nowMs);
    const list = buckets.get(label);
    if (list) list.push(item);
    else buckets.set(label, [item]);
  }
  return ORDER.flatMap((label) => {
    const list = buckets.get(label);
    return list ? [{ label, items: list }] : [];
  });
}
