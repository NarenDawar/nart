import { applyAppearance, DEFAULT_APPEARANCE, readCachedAppearance } from "./appearance";

beforeEach(() => {
  localStorage.clear();
  for (const a of ["data-theme", "data-text-size", "data-reading-width"])
    document.documentElement.removeAttribute(a);
});

test("appearance sets the theme, text size and reading width on the page", () => {
  applyAppearance({ theme: "dark", textSize: "large", readingWidth: "narrow" }, false);
  const d = document.documentElement.dataset;
  expect(d["theme"]).toBe("dark");
  expect(d["textSize"]).toBe("large");
  expect(d["readingWidth"]).toBe("narrow");
});

test("match system follows the operating system", () => {
  applyAppearance({ ...DEFAULT_APPEARANCE, theme: "system" }, true);
  expect(document.documentElement.dataset["theme"]).toBe("dark");
  applyAppearance({ ...DEFAULT_APPEARANCE, theme: "system" }, false);
  expect(document.documentElement.dataset["theme"]).toBe("light");
});

test("the last choice is remembered so the next launch does not flash", () => {
  expect(readCachedAppearance()).toEqual(DEFAULT_APPEARANCE);
  applyAppearance({ theme: "light", textSize: "small", readingWidth: "wide" }, true);
  expect(readCachedAppearance()).toEqual({
    theme: "light",
    textSize: "small",
    readingWidth: "wide",
  });
});

test("a damaged remembered value is ignored", () => {
  localStorage.setItem("moss.appearance", '{"theme":"purple","textSize":3}');
  expect(readCachedAppearance()).toEqual(DEFAULT_APPEARANCE);
  localStorage.setItem("moss.appearance", "not json");
  expect(readCachedAppearance()).toEqual(DEFAULT_APPEARANCE);
});
