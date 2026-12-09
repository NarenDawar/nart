import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { CompareSummary } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    libraryView: vi.fn(),
    listCompares: vi.fn(),
    getCompare: vi.fn(),
    deleteCompare: vi.fn(),
  },
  events: {
    compareStream: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));

import { commands } from "../../ipc/bindings";
import { Compare } from "./Compare";
import { NAME_ONE, NAME_THREE, NAME_TWO, compareView, installed, library } from "./testing";
import { resetCompareStore } from "./useCompare";

const VOTED: CompareSummary = {
  id: 2,
  prompt: "Write a haiku about rain on a tin roof",
  createdAt: 2000,
  voted: true,
  reveal: { nameA: NAME_ONE, nameB: NAME_TWO, verdict: "b" },
};
const UNVOTED: CompareSummary = {
  id: 3,
  prompt: "Explain tides to a ten year old",
  createdAt: 3000,
  voted: false,
  reveal: null,
};

beforeEach(() => {
  resetCompareStore();
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.libraryView).mockResolvedValue(
    library([installed(1, NAME_ONE), installed(2, NAME_TWO), installed(3, NAME_THREE)]),
  );
  vi.mocked(commands.listCompares).mockResolvedValue([UNVOTED, VOTED]);
});

function rows() {
  const list = screen.getByRole("list", { name: "Earlier comparisons" });
  return within(list).getAllByRole("listitem");
}

test("history_hides_names_for_unvoted_comparisons_and_confirms_delete", async () => {
  const user = userEvent.setup();
  render(<Compare onOpenPage={vi.fn()} onManage={vi.fn()} />);
  await screen.findByText(/Explain tides/);
  const [unvoted, voted] = rows() as [HTMLElement, HTMLElement];

  // Newest first; an unvoted one names no model.
  expect(unvoted).toHaveTextContent("Explain tides to a ten year old");
  expect(unvoted).toHaveTextContent("Not voted yet");
  for (const name of [NAME_ONE, NAME_TWO]) expect(unvoted).not.toHaveTextContent(name);
  expect(voted).toHaveTextContent(NAME_ONE);
  expect(voted).toHaveTextContent(NAME_TWO);
  expect(voted).toHaveTextContent(/B was better/);

  // Delete asks first; a refusal is shown in plain words.
  vi.mocked(commands.deleteCompare).mockRejectedValueOnce({
    kind: "busy",
    message: "A comparison is running. Wait for it to finish, then try again.",
  });
  await user.click(within(unvoted).getByRole("button", { name: /Delete/ }));
  const dialog = await screen.findByRole("alertdialog");
  expect(commands.deleteCompare).not.toHaveBeenCalled();
  await user.click(within(dialog).getByRole("button", { name: "Delete comparison" }));
  expect(commands.deleteCompare).toHaveBeenCalledWith(3);
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "A comparison is running. Wait for it to finish, then try again.",
  );

  vi.mocked(commands.deleteCompare).mockResolvedValueOnce(null);
  vi.mocked(commands.listCompares).mockResolvedValue([VOTED]);
  await user.click(within(dialog).getByRole("button", { name: "Delete comparison" }));
  await vi.waitFor(() => {
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });
  await vi.waitFor(() => {
    expect(rows()).toHaveLength(1);
  });
});

test("an earlier comparison opens in the same view", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({ id: 3, answerA: "Partly", statusA: "failed" }),
  );
  render(<Compare onOpenPage={vi.fn()} onManage={vi.fn()} />);
  await user.click(await screen.findByRole("button", { name: /^Explain tides/ }));
  expect(commands.getCompare).toHaveBeenCalledWith(3);
  expect(await screen.findByRole("region", { name: /Answer A/ })).toHaveTextContent("Partly");
  expect(screen.queryByRole("list", { name: "Earlier comparisons" })).not.toBeInTheDocument();
});
