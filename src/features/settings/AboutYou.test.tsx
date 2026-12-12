import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { AboutView } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    aboutView: vi.fn(),
    addAboutFact: vi.fn(),
    updateAboutFact: vi.fn(),
    deleteAboutFact: vi.fn(),
    setAboutEnabled: vi.fn(),
  },
}));

import { commands } from "../../ipc/bindings";
import { AboutYou } from "./AboutYou";

const VEG = { id: 1, text: "I'm vegetarian.", createdAt: 0 };
const OSLO = { id: 2, text: "I live in Oslo.", createdAt: 1 };
const VIEW: AboutView = {
  enabled: true,
  facts: [VEG, OSLO],
  maxFacts: 25,
  maxChars: 160,
};

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.aboutView).mockResolvedValue(VIEW);
});

test("shows the saved facts and how many of the limit are used", async () => {
  render(<AboutYou />);
  expect(await screen.findByText("I'm vegetarian.")).toBeInTheDocument();
  expect(screen.getByText("I live in Oslo.")).toBeInTheDocument();
  expect(screen.getByText("2 of 25")).toBeInTheDocument();
});

test("adds a fact from the input and clears it", async () => {
  const user = userEvent.setup();
  render(<AboutYou />);
  const input = await screen.findByRole("textbox", { name: "Add a fact" });
  await user.type(input, "I like tea.");
  vi.mocked(commands.addAboutFact).mockResolvedValue({
    ...VIEW,
    facts: [...VIEW.facts, { id: 3, text: "I like tea.", createdAt: 2 }],
  });

  await user.keyboard("{Enter}");

  expect(commands.addAboutFact).toHaveBeenCalledWith("I like tea.");
  await waitFor(() => {
    expect(input).toHaveValue("");
  });
});

test("a rejected add shows its reason and keeps the facts", async () => {
  const user = userEvent.setup();
  render(<AboutYou />);
  const input = await screen.findByRole("textbox", { name: "Add a fact" });
  await user.type(input, "Another fact");
  vi.mocked(commands.addAboutFact).mockRejectedValue({
    kind: "invalid",
    message: "You have saved the most facts there is room for.",
  });

  await user.click(screen.getByRole("button", { name: "Add" }));

  expect(await screen.findByRole("alert")).toHaveTextContent(
    "You have saved the most facts there is room for.",
  );
  expect(screen.getByText("I'm vegetarian.")).toBeInTheDocument();
});

test("edit saves with Enter", async () => {
  const user = userEvent.setup();
  render(<AboutYou />);
  await user.click(await screen.findByRole("button", { name: 'Edit "I\'m vegetarian."' }));
  const edit = screen.getByRole("textbox", { name: "Edit fact" });
  expect(edit).toHaveValue("I'm vegetarian.");
  await user.clear(edit);
  await user.type(edit, "I'm vegan.");
  vi.mocked(commands.updateAboutFact).mockResolvedValue({
    ...VIEW,
    facts: [{ ...VEG, text: "I'm vegan." }, OSLO],
  });

  await user.keyboard("{Enter}");

  expect(commands.updateAboutFact).toHaveBeenCalledWith(1, "I'm vegan.");
});

test("Escape cancels an edit", async () => {
  const user = userEvent.setup();
  render(<AboutYou />);
  await user.click(await screen.findByRole("button", { name: 'Edit "I\'m vegetarian."' }));
  const edit = screen.getByRole("textbox", { name: "Edit fact" });
  await user.clear(edit);
  await user.type(edit, "Something else");

  await user.keyboard("{Escape}");

  expect(screen.queryByRole("textbox", { name: "Edit fact" })).not.toBeInTheDocument();
  expect(commands.updateAboutFact).not.toHaveBeenCalled();
});

test("delete removes the fact at once", async () => {
  const user = userEvent.setup();
  render(<AboutYou />);
  vi.mocked(commands.deleteAboutFact).mockResolvedValue({
    ...VIEW,
    facts: [OSLO],
  });

  await user.click(await screen.findByRole("button", { name: 'Delete "I\'m vegetarian."' }));

  expect(commands.deleteAboutFact).toHaveBeenCalledWith(1);
});

test("the switch turns sending off", async () => {
  const user = userEvent.setup();
  render(<AboutYou />);
  const toggle = await screen.findByRole("switch", {
    name: "Use what you've told Nart about yourself",
  });
  vi.mocked(commands.setAboutEnabled).mockResolvedValue({ ...VIEW, enabled: false });

  await user.click(toggle);

  expect(commands.setAboutEnabled).toHaveBeenCalledWith(false);
});

test("an empty view says there is nothing yet", async () => {
  vi.mocked(commands.aboutView).mockResolvedValue({
    enabled: true,
    facts: [],
    maxFacts: 25,
    maxChars: 160,
  });
  render(<AboutYou />);
  expect(
    await screen.findByText("Nothing yet. Add a fact below, or save one from a page."),
  ).toBeInTheDocument();
});
