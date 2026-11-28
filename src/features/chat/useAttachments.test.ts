import { formatCount, insideRect, judge, tooBigText } from "./useAttachments";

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

test("judge: too big only past the most one message can hold, condense past what is free", () => {
  const f = (id: number, tokens: number) => ({
    id,
    filename: `f${String(id)}`,
    tokens,
    byteSize: 1,
  });
  const space = { room: 1000, limit: 3000 };
  const small = judge([f(1, 500)], space);
  expect(small.willCondense).toBe(false);
  const mid = judge([f(1, 2000)], space);
  expect(mid.chips[0]?.tooBig).toBeNull();
  expect(mid.willCondense).toBe(true);
  const big = judge([f(1, 2000), f(2, 1500)], space);
  expect(big.chips[1]?.tooBig).toEqual({ needs: 1500, room: 1000 });
  // removing the first frees the second
  expect(judge([f(2, 1500)], space).chips[0]?.tooBig).toBeNull();
});
