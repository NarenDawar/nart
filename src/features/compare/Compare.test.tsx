import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { CompareStream } from "../../ipc/bindings";

// A fake `compare://stream` bus.
const bus = vi.hoisted(() => ({ handler: null as null | ((e: { payload: unknown }) => void) }));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    libraryView: vi.fn(),
    startCompare: vi.fn(),
    stopCompare: vi.fn(),
    retryCompare: vi.fn(),
    getCompare: vi.fn(),
    listCompares: vi.fn(),
    voteCompare: vi.fn(),
    deleteCompare: vi.fn(),
    keepChatting: vi.fn(),
  },
  events: {
    compareStream: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { commands } from "../../ipc/bindings";
import { Compare } from "./Compare";
import { NAME_ONE, NAME_THREE, NAME_TWO, compareView, installed, library } from "./testing";
import { resetCompareStore } from "./useCompare";

const emit = (p: CompareStream) => {
  act(() => {
    bus.handler?.({ payload: p });
  });
};

const token = (side: "a" | "b", text: string) => {
  emit({ session: 7, side, kind: "token", text });
};

beforeEach(() => {
  resetCompareStore();
  bus.handler = null;
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.libraryView).mockResolvedValue(
    library([installed(1, NAME_ONE), installed(2, NAME_TWO), installed(3, NAME_THREE)]),
  );
  vi.mocked(commands.listCompares).mockResolvedValue([]);
  vi.mocked(commands.getCompare).mockResolvedValue(compareView({ statusA: "running" }));
  vi.mocked(commands.startCompare).mockResolvedValue(7);
  vi.mocked(commands.retryCompare).mockResolvedValue(null);
  vi.mocked(commands.stopCompare).mockResolvedValue(undefined);
});

function renderCompare(props: { sessionId?: number } = {}) {
  const onOpenPage = vi.fn();
  const onManage = vi.fn();
  render(
    <>
      <Compare {...props} onOpenPage={onOpenPage} onManage={onManage} />
      <input aria-label="Somewhere else" />
    </>,
  );
  return { onOpenPage, onManage };
}

async function startOne(user: ReturnType<typeof userEvent.setup>) {
  await user.type(await screen.findByRole("textbox", { name: /question/i }), "Explain tides");
  await user.click(screen.getByRole("button", { name: "Compare" }));
}

/** Every name and label a person or a screen reader could meet. */
function everythingShown(): string {
  const parts = [document.body.textContent];
  for (const el of document.body.querySelectorAll("*")) {
    for (const attr of ["aria-label", "title", "alt", "aria-description", "placeholder"]) {
      const v = el.getAttribute(attr);
      if (v !== null) parts.push(v);
    }
  }
  return parts.join(" ");
}

test("names_stay_hidden_until_the_vote_then_show", async () => {
  const user = userEvent.setup();
  // The start returns late: the first tokens arrive before its id does.
  let resolveStart: (id: number) => void = () => undefined;
  vi.mocked(commands.startCompare).mockReturnValue(
    new Promise((r) => {
      resolveStart = r;
    }),
  );
  renderCompare();
  await startOne(user);
  expect(commands.startCompare).toHaveBeenCalledWith("Explain tides", 1, 2);

  token("a", "The moon pulls ");
  await act(async () => {
    resolveStart(7);
    await Promise.resolve();
  });
  token("a", "on the sea.");
  expect(await screen.findByText(/The moon pulls on the sea\./)).toBeInTheDocument();

  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({
      answerA: "The moon pulls on the sea.",
      answerB: "Gravity, mostly.",
      statusA: "done",
      statusB: "done",
      canVote: true,
    }),
  );
  emit({ session: 7, side: "a", kind: "done", text: null });
  emit({ session: 7, side: "b", kind: "loading", text: null });
  token("b", "Gravity, mostly.");
  emit({ session: 7, side: "b", kind: "done", text: null });

  const better = await screen.findByRole("button", { name: /A is better/ });
  await vi.waitFor(() => {
    expect(better).toBeEnabled();
  });
  for (const name of [NAME_ONE, NAME_TWO, NAME_THREE]) {
    expect(everythingShown()).not.toContain(name);
  }

  vi.mocked(commands.voteCompare).mockResolvedValue({
    nameA: NAME_TWO,
    nameB: NAME_ONE,
    verdict: "a",
  });
  await user.click(better);
  expect(commands.voteCompare).toHaveBeenCalledWith(7, "a");
  const a = await screen.findByRole("region", { name: /Answer A/ });
  const b = screen.getByRole("region", { name: /Answer B/ });
  expect(await within(a).findByText(new RegExp(NAME_TWO))).toBeInTheDocument();
  expect(within(b).getByText(new RegExp(NAME_ONE))).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /A is better/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});

test("vote_is_disabled_until_both_answers_finish_and_keyboard_works", async () => {
  const user = userEvent.setup();
  renderCompare();
  await startOne(user);
  token("a", "First answer.");
  const better = await screen.findByRole("button", { name: /A is better/ });
  expect(better).toBeDisabled();
  expect(screen.getByText("Both answers have to finish before you can vote")).toBeInTheDocument();
  // The keys are shown on the buttons.
  expect(better).toHaveTextContent(/a/i);
  expect(better).toHaveAttribute("aria-keyshortcuts", "a");

  await user.keyboard("a");
  expect(commands.voteCompare).not.toHaveBeenCalled();

  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({
      answerA: "First answer.",
      answerB: "Second answer.",
      statusA: "done",
      statusB: "done",
      canVote: true,
    }),
  );
  emit({ session: 7, side: "a", kind: "done", text: null });
  token("b", "Second answer.");
  emit({ session: 7, side: "b", kind: "done", text: null });
  await vi.waitFor(() => {
    expect(better).toBeEnabled();
  });

  vi.mocked(commands.voteCompare).mockResolvedValue({
    nameA: NAME_ONE,
    nameB: NAME_TWO,
    verdict: "a",
  });
  // Typed in a text field, the key is only a letter.
  await user.type(screen.getByRole("textbox", { name: "Somewhere else" }), "a");
  expect(commands.voteCompare).not.toHaveBeenCalled();
  // With a modifier held it is not a vote either.
  (document.activeElement as HTMLElement).blur();
  await user.keyboard("{Control>}a{/Control}");
  expect(commands.voteCompare).not.toHaveBeenCalled();

  await user.keyboard("a");
  expect(commands.voteCompare).toHaveBeenCalledTimes(1);
  expect(commands.voteCompare).toHaveBeenCalledWith(7, "a");
});

test("a_failed_side_offers_try_again_and_blocks_the_vote", async () => {
  const user = userEvent.setup();
  renderCompare();
  await startOne(user);
  token("a", "Half an ans");
  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({ answerA: "Half an ans", statusA: "failed", statusB: "pending" }),
  );
  emit({ session: 7, side: "a", kind: "error", text: "Stopped. The answer so far is kept." });

  const a = screen.getByRole("region", { name: /Answer A/ });
  expect(await within(a).findByText("Stopped. The answer so far is kept.")).toBeInTheDocument();
  expect(within(a).getByText(/Half an ans/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /A is better/ })).toBeDisabled();
  expect(screen.getByText("Both answers have to finish before you can vote")).toBeInTheDocument();

  const again = await screen.findByRole("button", { name: "Try again" });
  await vi.waitFor(() => {
    expect(again).toBeEnabled();
  });
  await user.click(again);
  expect(commands.retryCompare).toHaveBeenCalledWith(7);
  // Only one run at a time: no second click while it runs.
  expect(screen.getByRole("button", { name: "Try again" })).toBeDisabled();
});

test("a failed start shows its reason once and clears the loading state", async () => {
  const user = userEvent.setup();
  renderCompare();
  await startOne(user);
  emit({ session: 7, side: "a", kind: "loading", text: null });
  const reason =
    "One of the two models isn't available now. Check Settings, under Models, then try again.";
  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({ statusA: "failed", statusB: "failed" }),
  );
  emit({ session: 7, side: "a", kind: "error", text: reason });
  emit({ session: 7, side: "b", kind: "error", text: reason });
  expect(await screen.findAllByText(reason)).toHaveLength(1);
  expect(screen.queryByText(/Loading the/)).not.toBeInTheDocument();
});

test("a refused start says why in plain words", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.startCompare).mockRejectedValue({
    kind: "busy",
    message: "A comparison is already running.",
  });
  renderCompare();
  await startOne(user);
  expect(await screen.findByRole("alert")).toHaveTextContent("A comparison is already running.");
  // Back on the form, with the question kept.
  expect(screen.getByRole("textbox", { name: /question/i })).toHaveValue("Explain tides");
});

test("shows_the_loading_second_model_state", async () => {
  const user = userEvent.setup();
  renderCompare();
  await startOne(user);
  token("a", "Tides rise twice a day.");
  const b = await screen.findByRole("region", { name: /Answer B/ });
  expect(within(b).getByText("Waiting")).toBeInTheDocument();
  emit({ session: 7, side: "a", kind: "done", text: null });
  emit({ session: 7, side: "b", kind: "loading", text: null });
  expect(await within(b).findByText("Loading the second model")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Stop" })).toBeEnabled();
  token("b", "Because of the moon.");
  expect(await within(b).findByText(/Because of the moon\./)).toBeInTheDocument();
  expect(within(b).queryByText("Loading the second model")).not.toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Stop" }));
  expect(commands.stopCompare).toHaveBeenCalledWith(7);
});

test("keep_chatting_opens_the_new_page", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({
      answerA: "One.",
      answerB: "Two.",
      statusA: "done",
      statusB: "done",
      reveal: { nameA: NAME_ONE, nameB: NAME_TWO, verdict: "b" },
    }),
  );
  let resolveKeep: (id: number) => void = () => undefined;
  vi.mocked(commands.keepChatting).mockReturnValue(
    new Promise((r) => {
      resolveKeep = r;
    }),
  );
  const { onOpenPage } = renderCompare({ sessionId: 7 });

  const keep = await screen.findAllByRole("button", { name: /^Keep chatting with/ });
  // The winner's button comes first.
  expect(keep.map((b) => b.textContent)).toEqual([
    `Keep chatting with ${NAME_TWO}`,
    `Keep chatting with ${NAME_ONE}`,
  ]);
  expect(screen.getByRole("button", { name: /B is better/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(screen.getByRole("button", { name: "New comparison" })).toBeInTheDocument();

  await user.click(keep[0] as HTMLElement);
  expect(commands.keepChatting).toHaveBeenCalledWith(7, "b");
  for (const b of screen.getAllByRole("button", { name: /^Keep chatting with/ }))
    expect(b).toBeDisabled();
  await act(async () => {
    resolveKeep(55);
    await Promise.resolve();
  });
  expect(onOpenPage).toHaveBeenCalledWith(55);
  expect(commands.keepChatting).toHaveBeenCalledTimes(1);
});

test("a comparison opened from history shows its saved half-finished state", async () => {
  vi.mocked(commands.getCompare).mockResolvedValue(
    compareView({ answerA: "All of A.", answerB: "Part of", statusA: "done", statusB: "failed" }),
  );
  renderCompare({ sessionId: 7 });
  const b = await screen.findByRole("region", { name: /Answer B/ });
  expect(await within(b).findByText(/Part of/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Try again" })).toBeEnabled();
  expect(screen.getByRole("button", { name: /A is better/ })).toBeDisabled();
});
