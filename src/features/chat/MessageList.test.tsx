import { act, render } from "@testing-library/react";
import type { ChatMessage } from "./useChatStream";
import { MessageList } from "./MessageList";

vi.mock("./Message", () => ({ Message: () => null }));

function reply(content: string, status: "streaming" | "complete"): ChatMessage {
  return {
    message: { id: 2, parentId: 1, role: "assistant", content, status },
    marker: null,
    sources: [],
  } as unknown as ChatMessage;
}

const noop = () => undefined;
const list = (m: ChatMessage) => (
  <MessageList
    messages={[m]}
    condensations={[]}
    busy={false}
    condensing={false}
    projectId={null}
    onRegenerate={noop}
    onEdit={noop}
    onSwitch={noop}
  />
);

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

test("screen readers hear the end of a reply that finishes with its last words", () => {
  const { container, rerender } = render(list(reply("The", "streaming")));
  const live = container.querySelector("[aria-live]");
  act(() => {
    vi.advanceTimersByTime(2000);
  });
  expect(live).toHaveTextContent(/^The$/);
  rerender(list(reply("The secret word is marzipan.", "complete")));
  expect(live).toHaveTextContent(/^secret word is marzipan\.$/);
});

test("a finished reply that was never streamed here is not read out", () => {
  const { container } = render(list(reply("An old reply.", "complete")));
  expect(container.querySelector("[aria-live]")).toBeEmptyDOMElement();
});
