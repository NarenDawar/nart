// Test helpers for the compare view: fake models and comparisons with names
// distinctive enough that a leak is easy to spot.
import type { CompareView, InstalledView, LibraryView } from "../../ipc/bindings";

export const NAME_ONE = "Zephyr Quill 7B";
export const NAME_TWO = "Orchid Lantern 3B";
export const NAME_THREE = "Basalt Finch 1B";

export function installed(id: number, name: string, filePresent = true): InstalledView {
  return {
    id,
    name,
    file: `${name.replaceAll(" ", "-")}.gguf`,
    repo: `someone/${name.replaceAll(" ", "-")}-GGUF`,
    quant: "Q4_K_M",
    sizeBytes: 2_000_000_000,
    license: "Apache-2.0",
    installedAt: 1,
    lastUsed: null,
    isDefault: id === 1,
    filePresent,
    seesPictures: false,
    addonReady: false,
    addonBytes: null,
  };
}

export function library(models: InstalledView[]): LibraryView {
  return { catalog: [], installed: models, modelDir: "C:/models" };
}

export function compareView(patch: Partial<CompareView> = {}): CompareView {
  return {
    id: 7,
    prompt: "Explain tides to a ten year old.",
    answerA: "",
    answerB: "",
    statusA: "pending",
    statusB: "pending",
    canVote: false,
    reveal: null,
    ...patch,
  };
}
