import { applyTheme } from "./theme";

afterEach(() => {
  delete document.documentElement.dataset["theme"];
});

test("system pref follows OS", () => {
  expect(applyTheme("system", true)).toBe("dark");
  expect(document.documentElement.dataset["theme"]).toBe("dark");
  expect(applyTheme("system", false)).toBe("light");
  expect(document.documentElement.dataset["theme"]).toBe("light");
});

test("explicit pref wins over OS", () => {
  expect(applyTheme("light", true)).toBe("light");
  expect(document.documentElement.dataset["theme"]).toBe("light");
  expect(applyTheme("dark", false)).toBe("dark");
  expect(document.documentElement.dataset["theme"]).toBe("dark");
});
