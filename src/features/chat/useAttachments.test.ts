import { formatCount, insideRect, tooBigText } from "./useAttachments";

test("counts use thousands separators and the too-big line is exact", () => {
  expect(formatCount(9400)).toBe("9,400");
  expect(tooBigText({ needs: 9400, room: 3100 })).toBe("Too big: needs 9,400, room for 3,100");
});

test("a drop lands on the composer only inside its box, in physical pixels", () => {
  const rect = { left: 100, right: 500, top: 600, bottom: 700 };
  expect(insideRect({ x: 300, y: 650 }, rect, 1)).toBe(true);
  expect(insideRect({ x: 300, y: 400 }, rect, 1)).toBe(false);
  // at 150% scaling the same spot is 1.5 times further from the corner
  expect(insideRect({ x: 450, y: 975 }, rect, 1.5)).toBe(true);
  expect(insideRect({ x: 450, y: 600 }, rect, 1.5)).toBe(false);
});
