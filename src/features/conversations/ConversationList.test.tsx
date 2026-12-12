import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({ commands: {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn() }));

import type { ConversationSummary } from "../../ipc/bindings";
import { ConversationList } from "./ConversationList";

function summary(overrides: Partial<ConversationSummary> = {}): ConversationSummary {
  return {
    id: 7,
    title: "Tides",
    createdAt: Date.now(),
    updatedAt: Date.now(),
    modelId: null,
    activeLeafId: null,
    pinned: false,
    projectId: null,
    ...overrides,
  };
}

test("choosing Print or save as PDF from a page's menu calls onPrint with its id", async () => {
  const user = userEvent.setup();
  const onPrint = vi.fn();
  render(
    <ConversationList
      items={[summary()]}
      loading={false}
      error={null}
      search=""
      onSearch={() => undefined}
      selectedId={null}
      onSelect={() => undefined}
      onPrint={onPrint}
      onRename={vi.fn(() => Promise.resolve())}
      onDelete={vi.fn(() => Promise.resolve())}
    />,
  );

  await user.click(screen.getByRole("button", { name: "More for Tides" }));
  await user.click(await screen.findByRole("menuitem", { name: "Print or save as PDF" }));

  expect(onPrint).toHaveBeenCalledWith(7);
});
