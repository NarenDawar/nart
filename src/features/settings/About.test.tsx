import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: { betaHardwareReport: vi.fn() },
}));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(() => Promise.resolve("0.1.0")),
}));

import { getVersion } from "@tauri-apps/api/app";
import { commands } from "../../ipc/bindings";
import { About } from "./About";

const REPORT = "## Nart hardware report";

function setClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
}

beforeEach(() => {
  vi.mocked(commands.betaHardwareReport).mockReset();
  vi.mocked(commands.betaHardwareReport).mockResolvedValue(REPORT);
  vi.mocked(getVersion).mockResolvedValue("0.1.0");
});

test("shows_the_version", async () => {
  render(<About />);
  expect(await screen.findByText("Nart 0.1.0")).toBeInTheDocument();
});

test("copies_the_report", async () => {
  const user = userEvent.setup();
  const writeText = vi.fn().mockResolvedValue(undefined);
  setClipboard(writeText);
  render(<About />);

  await user.click(screen.getByRole("button", { name: "Copy hardware report" }));

  await waitFor(() => {
    expect(writeText).toHaveBeenCalledWith(REPORT);
  });
  expect(await screen.findByRole("status")).toHaveTextContent("Copied");
});

test("copy_failure_says_so", async () => {
  const user = userEvent.setup();
  const writeText = vi.fn().mockRejectedValue(new Error("denied"));
  setClipboard(writeText);
  render(<About />);

  await user.click(screen.getByRole("button", { name: "Copy hardware report" }));

  expect(await screen.findByText(/Could not copy/)).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Hardware report" })).toHaveValue(REPORT);
});
