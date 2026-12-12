import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { AboutView } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: { addAboutFact: vi.fn() },
}));

import { commands } from "../../ipc/bindings";
import { AboutChip } from "./AboutChip";

const VIEW: AboutView = {
  enabled: true,
  facts: [],
  maxFacts: 25,
  maxChars: 160,
};

beforeEach(() => {
  vi.mocked(commands.addAboutFact).mockReset();
});

test("shows the fact in the input", () => {
  render(<AboutChip text="I'm vegetarian." onDone={() => undefined} />);
  expect(screen.getByRole("textbox", { name: "Fact" })).toHaveValue("I'm vegetarian.");
});

test("Save sends the edited text and closes after three seconds", async () => {
  const user = userEvent.setup();
  const onDone = vi.fn();
  vi.mocked(commands.addAboutFact).mockResolvedValue(VIEW);
  render(<AboutChip text="I'm vegetarian." onDone={onDone} />);

  const input = screen.getByRole("textbox", { name: "Fact" });
  await user.clear(input);
  await user.type(input, "I'm vegan.");

  // The three-second message only: fake the timer it schedules.
  vi.useFakeTimers();
  try {
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await act(async () => {
      await Promise.resolve();
    });

    expect(commands.addAboutFact).toHaveBeenCalledWith("I'm vegan.");
    expect(screen.getByRole("status")).toHaveTextContent("Saved. You can change it in Settings.");
    expect(onDone).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(3000);
    });
    expect(onDone).toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

test("Not now closes without saving", async () => {
  const user = userEvent.setup();
  const onDone = vi.fn();
  render(<AboutChip text="I'm vegetarian." onDone={onDone} />);

  await user.click(screen.getByRole("button", { name: "Not now" }));

  expect(onDone).toHaveBeenCalled();
  expect(commands.addAboutFact).not.toHaveBeenCalled();
});

test("a rejected save shows its reason and stays open", async () => {
  const user = userEvent.setup();
  const onDone = vi.fn();
  vi.mocked(commands.addAboutFact).mockRejectedValue({
    kind: "invalid",
    message: "You have saved the most facts there is room for.",
  });
  render(<AboutChip text="I'm vegetarian." onDone={onDone} />);

  await user.click(screen.getByRole("button", { name: "Save" }));

  expect(await screen.findByRole("alert")).toHaveTextContent(
    "You have saved the most facts there is room for.",
  );
  expect(onDone).not.toHaveBeenCalled();
});
