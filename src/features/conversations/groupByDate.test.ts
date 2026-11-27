import { groupByDate } from "./groupByDate";

const at = (y: number, m: number, d: number, h = 12) => new Date(y, m - 1, d, h).getTime();

test("groups by Today / Yesterday / Previous 7 days / Earlier", () => {
  const now = new Date(2026, 10, 27, 9, 30); // 27 Nov 2026, 09:30 local
  const items = [
    { id: 1, updatedAt: at(2026, 11, 27, 0) }, // just after midnight today
    { id: 2, updatedAt: at(2026, 11, 26, 23) }, // late yesterday
    { id: 3, updatedAt: at(2026, 11, 21) }, // six days ago
    { id: 4, updatedAt: at(2026, 11, 2) }, // weeks ago
  ];
  const groups = groupByDate(items, now);
  expect(groups.map((g) => g.label)).toEqual(["Today", "Yesterday", "Previous 7 days", "Earlier"]);
  expect(groups.map((g) => g.items.map((i) => i.id))).toEqual([[1], [2], [3], [4]]);
});

test("leaves out empty groups and keeps the given order inside a group", () => {
  const now = new Date(2026, 10, 27, 18);
  const items = [
    { id: 7, updatedAt: at(2026, 11, 27, 17) },
    { id: 8, updatedAt: at(2026, 11, 27, 8) },
    { id: 9, updatedAt: at(2025, 1, 1) },
  ];
  const groups = groupByDate(items, now);
  expect(groups.map((g) => g.label)).toEqual(["Today", "Earlier"]);
  expect(groups[0]?.items.map((i) => i.id)).toEqual([7, 8]);
});
