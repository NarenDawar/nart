import { act, render, screen } from "@testing-library/react";

vi.mock("../ipc/bindings", () => ({
  commands: { engineStatus: vi.fn(), retryEngine: vi.fn() },
}));

import { commands, type EngineStatus } from "../ipc/bindings";
import { EngineNote } from "./EngineNote";

const ready: EngineStatus = { phase: "ready", message: null, cpuOnly: false, blocked: false };
const gaveUp: EngineStatus = {
  phase: "failed",
  message: "The model stopped working and could not be restarted. Try again, or restart the app.",
  cpuOnly: false,
  blocked: false,
};

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(commands.engineStatus).mockReset();
  vi.mocked(commands.retryEngine).mockReset();
});

afterEach(() => {
  vi.useRealTimers();
});

test("an engine that stops for good after being ready offers Try again", async () => {
  vi.mocked(commands.engineStatus).mockResolvedValueOnce(ready).mockResolvedValue(gaveUp);
  vi.mocked(commands.retryEngine).mockResolvedValue(undefined);
  render(<EngineNote />);
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.queryByRole("button", { name: "Try again" })).not.toBeInTheDocument();

  // Still watching after ready: the next check finds the failure.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(3000);
  });
  const button = screen.getByRole("button", { name: "Try again" });
  expect(screen.getByText("The model is not running")).toBeInTheDocument();

  vi.mocked(commands.engineStatus).mockResolvedValue({ ...ready, phase: "starting" });
  await act(async () => {
    button.click();
    await Promise.resolve();
  });
  expect(commands.retryEngine).toHaveBeenCalled();
  expect(screen.getByText("Loading the model")).toBeInTheDocument();
});
