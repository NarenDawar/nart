import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type { Preset } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    listPresets: vi.fn(),
    savePreset: vi.fn(),
    duplicatePreset: vi.fn(),
    deletePreset: vi.fn(),
    exportPreset: vi.fn(),
    importPreset: vi.fn(),
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

import { open, save } from "@tauri-apps/plugin-dialog";
import { commands } from "../../ipc/bindings";
import { Presets } from "./Presets";

const preset = (id: number, name: string, builtin: boolean): Preset => ({
  id,
  name,
  builtin,
  systemPrompt: `You are ${name}.`,
  temperature: 0.7,
  topP: 0.9,
  topK: 40,
  minP: 0.05,
  repeatPenalty: 1.1,
  maxTokens: null,
  contextSize: null,
});

const LIST = [preset(1, "Balanced", true), preset(2, "Precise", true), preset(100, "Notes", false)];

function Harness() {
  const [advanced, setAdvanced] = useState(false);
  return <Presets showAdvanced={advanced} onShowAdvanced={setAdvanced} />;
}

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.listPresets).mockResolvedValue(structuredClone(LIST));
  vi.mocked(open).mockReset();
  vi.mocked(save).mockReset();
});

test("advanced preset fields hidden by default", async () => {
  const user = userEvent.setup();
  render(<Harness />);
  await user.click(await screen.findByRole("radio", { name: /Notes/ }));
  expect(screen.getByRole("textbox", { name: "System prompt" })).toBeInTheDocument();
  expect(screen.getByRole("spinbutton", { name: /Temperature/ })).toBeInTheDocument();
  expect(screen.queryByRole("spinbutton", { name: /Top P/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("spinbutton", { name: /Context size/ })).not.toBeInTheDocument();

  await user.click(screen.getByRole("switch", { name: "Show advanced" }));
  expect(screen.getByRole("spinbutton", { name: /Top P/ })).toBeInTheDocument();
  expect(screen.getByRole("spinbutton", { name: /Repeat penalty/ })).toBeInTheDocument();
  expect(screen.getByRole("spinbutton", { name: /Context size/ })).toBeInTheDocument();
  // Honest about when a context size applies.
  expect(screen.getByText(/next time the model loads/i)).toBeInTheDocument();
});

test("built-in presets cannot be edited, only duplicated", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.duplicatePreset).mockResolvedValue({
    ...preset(101, "Balanced copy", false),
  });
  render(<Harness />);
  await user.click(await screen.findByRole("radio", { name: /Balanced/ }));
  expect(screen.getByRole("textbox", { name: "System prompt" })).toHaveAttribute("readonly");
  expect(screen.queryByRole("button", { name: "Save preset" })).not.toBeInTheDocument();
  expect(screen.getByText(/Duplicate it to make your own/)).toBeInTheDocument();

  vi.mocked(commands.listPresets).mockResolvedValue([...LIST, preset(101, "Balanced copy", false)]);
  await user.click(screen.getByRole("button", { name: "Duplicate" }));
  expect(commands.duplicatePreset).toHaveBeenCalledWith(1);
  expect(await screen.findByRole("radio", { name: /Balanced copy/ })).toBeChecked();
});

test("a custom preset saves what was typed", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.savePreset).mockImplementation((p) =>
    Promise.resolve({ ...p, id: 100, builtin: false }),
  );
  render(<Harness />);
  await user.click(await screen.findByRole("radio", { name: /Notes/ }));
  const temp = screen.getByRole("spinbutton", { name: /Temperature/ });
  await user.clear(temp);
  await user.type(temp, "0.3");
  await user.click(screen.getByRole("button", { name: "Save preset" }));
  expect(commands.savePreset).toHaveBeenCalledWith({
    id: 100,
    name: "Notes",
    systemPrompt: "You are Notes.",
    temperature: 0.3,
    topP: 0.9,
    topK: 40,
    minP: 0.05,
    repeatPenalty: 1.1,
    maxTokens: null,
    contextSize: null,
  });
  expect(await screen.findByText("Saved.")).toBeInTheDocument();
});

test("a refused save shows the plain reason", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.savePreset).mockRejectedValue({
    kind: "invalid",
    message: "Temperature must be between 0 and 2. Change it and try again.",
  });
  render(<Harness />);
  await user.click(await screen.findByRole("radio", { name: /Notes/ }));
  await user.click(screen.getByRole("button", { name: "Save preset" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/between 0 and 2/);
});

test("deleting a preset asks first", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.deletePreset).mockResolvedValue(null);
  render(<Harness />);
  await user.click(await screen.findByRole("radio", { name: /Notes/ }));
  await user.click(screen.getByRole("button", { name: "Delete" }));
  expect(commands.deletePreset).not.toHaveBeenCalled();
  const dialog = await screen.findByRole("alertdialog", { name: "Delete the preset Notes?" });
  await user.click(within(dialog).getByRole("button", { name: "Delete preset" }));
  expect(commands.deletePreset).toHaveBeenCalledWith(100);
});

test("import and export use the file pickers", async () => {
  const user = userEvent.setup();
  vi.mocked(open).mockResolvedValue("C:/Users/me/Downloads/story.json");
  vi.mocked(commands.importPreset).mockResolvedValue(preset(102, "Story", false));
  vi.mocked(save).mockResolvedValue("C:/Users/me/Documents/Notes.json");
  vi.mocked(commands.exportPreset).mockResolvedValue(null);
  render(<Harness />);

  await user.click(await screen.findByRole("radio", { name: /Notes/ }));
  await user.click(screen.getByRole("button", { name: "Export" }));
  expect(commands.exportPreset).toHaveBeenCalledWith(100, "C:/Users/me/Documents/Notes.json");
  expect(await screen.findByText(/Saved Notes\.json/)).toBeInTheDocument();

  vi.mocked(commands.listPresets).mockResolvedValue([...LIST, preset(102, "Story", false)]);
  await user.click(screen.getByRole("button", { name: "Import a preset" }));
  expect(commands.importPreset).toHaveBeenCalledWith("C:/Users/me/Downloads/story.json");
  expect(await screen.findByRole("radio", { name: /Story/ })).toBeChecked();
});
