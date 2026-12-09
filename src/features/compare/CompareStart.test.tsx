import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    libraryView: vi.fn(),
    startCompare: vi.fn(),
    listCompares: vi.fn(),
    getCompare: vi.fn(),
  },
  events: {
    compareStream: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));

import { commands } from "../../ipc/bindings";
import { Compare } from "./Compare";
import { NAME_ONE, NAME_THREE, NAME_TWO, installed, library } from "./testing";
import { resetCompareStore } from "./useCompare";

beforeEach(() => {
  resetCompareStore();
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.listCompares).mockResolvedValue([]);
  vi.mocked(commands.startCompare).mockReturnValue(new Promise(() => undefined));
});

function optionNames(select: HTMLElement): string[] {
  return within(select)
    .getAllByRole("option")
    .map((o) => o.textContent);
}

test("the_same_model_cannot_be_picked_twice", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.libraryView).mockResolvedValue(
    library([installed(1, NAME_ONE), installed(2, NAME_TWO), installed(3, NAME_THREE)]),
  );
  render(<Compare onOpenPage={vi.fn()} onManage={vi.fn()} />);
  const first = await screen.findByRole("combobox", { name: "First model" });
  const second = screen.getByRole("combobox", { name: "Second model" });
  expect(optionNames(first)).toEqual([NAME_ONE, NAME_TWO, NAME_THREE]);
  expect(optionNames(second)).toEqual([NAME_TWO, NAME_THREE]);

  await user.selectOptions(first, NAME_TWO);
  expect(optionNames(second)).toEqual([NAME_ONE, NAME_THREE]);
  expect(second).not.toHaveValue("2");

  await user.selectOptions(second, NAME_THREE);
  await user.type(screen.getByRole("textbox", { name: /question/i }), "Hello");
  await user.click(screen.getByRole("button", { name: "Compare" }));
  expect(commands.startCompare).toHaveBeenCalledWith("Hello", 2, 3);
});

test("compare waits for a question", async () => {
  vi.mocked(commands.libraryView).mockResolvedValue(
    library([installed(1, NAME_ONE), installed(2, NAME_TWO)]),
  );
  render(<Compare onOpenPage={vi.fn()} onManage={vi.fn()} />);
  expect(await screen.findByRole("button", { name: "Compare" })).toBeDisabled();
});

test("fewer_than_two_models_explains_and_links_to_the_library", async () => {
  const user = userEvent.setup();
  // The second model's file is gone, so only one can answer.
  vi.mocked(commands.libraryView).mockResolvedValue(
    library([installed(1, NAME_ONE), installed(2, NAME_TWO, false)]),
  );
  const onManage = vi.fn();
  render(<Compare onOpenPage={vi.fn()} onManage={onManage} />);
  expect(await screen.findByText("Compare needs two models on this computer")).toBeInTheDocument();
  expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Compare" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /Models/ }));
  expect(onManage).toHaveBeenCalledWith("models");
});
