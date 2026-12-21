import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { Composer } from "./Composer";
import type { MemoryView } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    speechModelStatus: vi.fn(),
    downloadSpeechModel: vi.fn(),
    cancelSpeechModelDownload: vi.fn(),
    startDictation: vi.fn(),
    stopDictation: vi.fn(),
    cancelDictation: vi.fn(),
  },
  events: {
    voiceModelDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    voiceLevel: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    voiceLimit: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));

import { commands } from "../../ipc/bindings";

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.speechModelStatus).mockResolvedValue({
    installed: false,
    sizeBytes: 59_707_625,
    downloading: false,
  });
  vi.mocked(commands.downloadSpeechModel).mockResolvedValue(null);
  vi.mocked(commands.cancelSpeechModelDownload).mockResolvedValue(null);
  vi.mocked(commands.startDictation).mockResolvedValue(null);
  vi.mocked(commands.stopDictation).mockResolvedValue({ text: "", limitReached: false });
  vi.mocked(commands.cancelDictation).mockResolvedValue(null);
});

const memory: MemoryView = { used: 46, capacity: 100, state: { kind: "ok" } };

function Harness(props: {
  onSend?: (t: string) => void;
  onStop?: () => void;
  streaming?: boolean;
  memory?: MemoryView | null;
  think?: boolean;
  canThink?: boolean;
  onThinkChange?: (on: boolean) => void;
  web?: boolean;
  canUseWeb?: boolean;
  onWebChange?: (on: boolean) => void;
  webProvider?: string;
}) {
  const [value, setValue] = useState("");
  return (
    <Composer
      value={value}
      onChange={setValue}
      onSend={props.onSend ?? (() => undefined)}
      onStop={props.onStop ?? (() => undefined)}
      streaming={props.streaming ?? false}
      pending={false}
      memory={props.memory === undefined ? memory : props.memory}
      think={props.think ?? false}
      onThinkChange={props.onThinkChange ?? (() => undefined)}
      canThink={props.canThink ?? true}
      web={props.web ?? false}
      onWebChange={props.onWebChange ?? (() => undefined)}
      canUseWeb={props.canUseWeb ?? false}
      webProvider={props.webProvider ?? "DuckDuckGo"}
    />
  );
}

test("composer shows memory used", () => {
  render(<Harness />);
  expect(screen.getByText("46% memory used")).toBeInTheDocument();
});

test("composer hides memory when no model can measure it", () => {
  render(<Harness memory={null} />);
  expect(screen.queryByText(/memory used/)).not.toBeInTheDocument();
});

test("composer explains a nearly full memory in one line", () => {
  render(<Harness memory={{ used: 83, capacity: 100, state: { kind: "warn" } }} />);
  expect(screen.getByText("83% memory used")).toBeInTheDocument();
  expect(screen.getByText(/condensed to make room/)).toBeInTheDocument();
});

test("Enter sends, Shift+Enter adds a line, Esc stops", async () => {
  const user = userEvent.setup();
  const onSend = vi.fn();
  const onStop = vi.fn();
  const { rerender } = render(<Harness onSend={onSend} onStop={onStop} />);
  const box = screen.getByRole("textbox", { name: "Message" });

  await user.type(box, "first line{Shift>}{Enter}{/Shift}second");
  expect(box).toHaveValue("first line\nsecond");
  expect(onSend).not.toHaveBeenCalled();

  await user.keyboard("{Enter}");
  expect(onSend).toHaveBeenCalledWith("first line\nsecond");
  expect(box).toHaveValue("");

  rerender(<Harness onSend={onSend} onStop={onStop} streaming />);
  await user.click(screen.getByRole("textbox", { name: "Message" }));
  await user.keyboard("{Escape}");
  expect(onStop).toHaveBeenCalledOnce();
  expect(screen.getByRole("button", { name: "Stop writing" })).toBeInTheDocument();
});

test("an empty message is not sent", async () => {
  const user = userEvent.setup();
  const onSend = vi.fn();
  render(<Harness onSend={onSend} />);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "   {Enter}");
  expect(onSend).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
});

test("a file chip names the file and its tokens and is removed from the keyboard", async () => {
  const user = userEvent.setup();
  const onRemoveFile = vi.fn();
  render(
    <Composer
      value="hi"
      onChange={() => undefined}
      onSend={() => undefined}
      onStop={() => undefined}
      streaming={false}
      pending={false}
      memory={memory}
      think={false}
      onThinkChange={() => undefined}
      canThink={true}
      web={false}
      onWebChange={() => undefined}
      canUseWeb={false}
      webProvider="DuckDuckGo"
      files={[
        {
          id: 3,
          filename: "budget.csv",
          tokens: 12_345,
          byteSize: 9,
          picture: null,
          tooBig: null,
        },
      ]}
      onRemoveFile={onRemoveFile}
      onAttach={() => undefined}
    />,
  );
  expect(screen.getByText("budget.csv")).toBeInTheDocument();
  expect(screen.getByText("12,345 tokens")).toBeInTheDocument();
  await user.tab(); // the chips come before the field, so the first stop is Remove
  expect(screen.getByRole("button", { name: "Remove budget.csv" })).toHaveFocus();
  await user.keyboard("{Enter}");
  expect(onRemoveFile).toHaveBeenCalledWith(3);
});

test("the Think button shows its state and toggles", async () => {
  const user = userEvent.setup();
  const onThinkChange = vi.fn();
  const { rerender } = render(<Harness onThinkChange={onThinkChange} />);
  const button = screen.getByRole("button", { name: "Think" });
  expect(button).toHaveAttribute("aria-pressed", "false");
  await user.click(button);
  expect(onThinkChange).toHaveBeenCalledWith(true);

  rerender(<Harness think onThinkChange={onThinkChange} />);
  expect(screen.getByRole("button", { name: "Think" })).toHaveAttribute("aria-pressed", "true");
});

test("a model that cannot think hides the Think button", () => {
  render(<Harness canThink={false} />);
  expect(screen.queryByRole("button", { name: "Think" })).not.toBeInTheDocument();
});

test("shows Web only when canUseWeb", () => {
  const { rerender } = render(<Harness canUseWeb={false} />);
  expect(screen.queryByRole("button", { name: "Web" })).not.toBeInTheDocument();
  rerender(<Harness canUseWeb />);
  expect(screen.getByRole("button", { name: "Web" })).toHaveAttribute("aria-pressed", "false");
});

test("toggles Web via onWebChange", async () => {
  const user = userEvent.setup();
  const onWebChange = vi.fn();
  const { rerender } = render(<Harness canUseWeb onWebChange={onWebChange} />);
  await user.click(screen.getByRole("button", { name: "Web" }));
  expect(onWebChange).toHaveBeenCalledWith(true);

  rerender(<Harness canUseWeb web onWebChange={onWebChange} />);
  await user.click(screen.getByRole("button", { name: "Web" }));
  expect(onWebChange).toHaveBeenCalledWith(false);
});

test("shows the hint while Web is on", () => {
  const { rerender } = render(<Harness canUseWeb web />);
  expect(screen.getByText("This message may search the web with DuckDuckGo.")).toBeInTheDocument();
  rerender(<Harness canUseWeb web={false} />);
  expect(
    screen.queryByText("This message may search the web with DuckDuckGo."),
  ).not.toBeInTheDocument();
});

test("names the search provider", () => {
  render(<Harness canUseWeb web webProvider="localhost:8888" />);
  expect(
    screen.getByText("This message may search the web with localhost:8888."),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Web" })).toHaveAttribute(
    "title",
    "Search the web for this message (localhost:8888)",
  );
});

const pictureChip = {
  id: 5,
  filename: "shot.png",
  tokens: 120,
  byteSize: 4096,
  picture: { thumb: "data:image/png;base64,thumb", width: 64, height: 48 },
  tooBig: null,
};

function pictureStatus(state: "ready" | "needsAddon" | "unable") {
  return {
    state,
    modelId: 1,
    modelName: "Qwen3.5 4B",
    addonBytes: 640 * 1024 ** 2,
    message: state === "unable" ? "Pictures work with models on this computer." : null,
  };
}

function compose(props: {
  value?: string;
  files?: (typeof pictureChip)[];
  pictures?: {
    status: ReturnType<typeof pictureStatus> | null;
    progress: { downloaded: number; total: number | null } | null;
    problem: string | null;
    onDownload: () => void;
    onCancel: () => void;
  } | null;
  onPastePictures?: (files: File[]) => void;
}) {
  return (
    <Composer
      value={props.value ?? ""}
      onChange={() => undefined}
      onSend={() => undefined}
      onStop={() => undefined}
      streaming={false}
      pending={false}
      memory={memory}
      think={false}
      onThinkChange={() => undefined}
      canThink={true}
      web={false}
      onWebChange={() => undefined}
      canUseWeb={false}
      webProvider="DuckDuckGo"
      files={props.files ?? []}
      pictures={props.pictures ?? null}
      onPastePictures={props.onPastePictures}
    />
  );
}

test("a picture chip renders its thumbnail", () => {
  const { container } = render(compose({ files: [pictureChip] }));
  const img = container.querySelector("img.chip__thumb");
  expect(img).toHaveAttribute("src", pictureChip.picture.thumb);
  expect(img).toHaveAttribute("width", "32");
  expect(img).toHaveAttribute("height", "32");
  expect(screen.getByText("shot.png")).toBeInTheDocument();
  expect(screen.getByText("120 tokens")).toBeInTheDocument();
});

test("a picture lets an empty message be sent only when the model can see it", () => {
  const pictures = (status: ReturnType<typeof pictureStatus>) => ({
    status,
    progress: null,
    problem: null,
    onDownload: () => undefined,
    onCancel: () => undefined,
  });
  const { rerender } = render(
    compose({ files: [pictureChip], pictures: pictures(pictureStatus("ready")) }),
  );
  expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
  rerender(compose({ files: [pictureChip], pictures: pictures(pictureStatus("needsAddon")) }));
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
});

test("the download button asks for the add-on", async () => {
  const user = userEvent.setup();
  const onDownload = vi.fn();
  render(
    compose({
      files: [pictureChip],
      pictures: {
        status: pictureStatus("needsAddon"),
        progress: null,
        problem: null,
        onDownload,
        onCancel: () => undefined,
      },
    }),
  );
  expect(
    screen.getByText("To see pictures, Qwen3.5 4B needs a 640 MB add-on."),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Download add-on" }));
  expect(onDownload).toHaveBeenCalled();
});

test("pasting an image calls onPastePictures, pasting text does not", () => {
  const onPastePictures = vi.fn();
  render(compose({ onPastePictures }));
  const box = screen.getByRole("textbox", { name: "Message" });
  const file = new File(["x"], "shot.png", { type: "image/png" });
  fireEvent.paste(box, {
    clipboardData: {
      getData: () => "",
      files: [file],
    },
  });
  expect(onPastePictures).toHaveBeenCalledWith([file]);

  onPastePictures.mockClear();
  fireEvent.paste(box, {
    clipboardData: {
      getData: (type: string) => (type === "text/plain" ? "hello" : ""),
      files: [file],
    },
  });
  expect(onPastePictures).not.toHaveBeenCalled();

  fireEvent.paste(box, {
    clipboardData: {
      getData: (type: string) => (type === "text/plain" ? "hello" : ""),
      files: [],
    },
  });
  expect(onPastePictures).not.toHaveBeenCalled();
});

test("without the speech model, Dictate shows the prompt and Not now closes it", async () => {
  const user = userEvent.setup();
  render(<Harness />);
  await act(async () => {});
  const dictate = screen.getByRole("button", { name: "Dictate" });
  expect(dictate).toHaveAttribute("aria-pressed", "false");
  await user.click(dictate);
  expect(
    screen.getByText(
      "To type with your voice, Nart needs a 60 MB speech model. It runs on this computer; your voice never leaves it.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Download" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Download" }));
  expect(commands.downloadSpeechModel).toHaveBeenCalledTimes(1);
  expect(commands.startDictation).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Not now" }));
  expect(screen.queryByText(/needs a 60 MB speech model/)).not.toBeInTheDocument();
});

test("with the speech model, Dictate records then inserts the text at the caret", async () => {
  vi.mocked(commands.speechModelStatus).mockResolvedValue({
    installed: true,
    sizeBytes: 59_707_625,
    downloading: false,
  });
  vi.mocked(commands.stopDictation).mockResolvedValue({ text: "there", limitReached: false });
  const user = userEvent.setup();
  render(<Harness />);
  await act(async () => {});
  const box = screen.getByRole("textbox", { name: "Message" });
  await user.type(box, "Hi");
  const dictate = screen.getByRole("button", { name: "Dictate" });

  await user.click(dictate);
  expect(commands.startDictation).toHaveBeenCalledTimes(1);
  expect(dictate).toHaveAttribute("aria-pressed", "true");
  expect(dictate).toHaveAttribute("title", "Stop");

  await user.click(dictate);
  await waitFor(() => {
    expect(box).toHaveValue("Hi there");
  });
  expect(commands.stopDictation).toHaveBeenCalledTimes(1);
  expect(box).toHaveFocus();
  expect((box as HTMLTextAreaElement).selectionStart).toBe(8);
  expect(dictate).toHaveAttribute("aria-pressed", "false");
});

test("Esc while recording cancels dictation", async () => {
  vi.mocked(commands.speechModelStatus).mockResolvedValue({
    installed: true,
    sizeBytes: 59_707_625,
    downloading: false,
  });
  const user = userEvent.setup();
  render(<Harness />);
  await act(async () => {});
  const box = screen.getByRole("textbox", { name: "Message" });
  await user.click(box);
  const dictate = screen.getByRole("button", { name: "Dictate" });
  await user.click(dictate);
  expect(dictate).toHaveAttribute("aria-pressed", "true");
  await user.keyboard("{Escape}");
  expect(commands.cancelDictation).toHaveBeenCalled();
  await waitFor(() => {
    expect(dictate).toHaveAttribute("aria-pressed", "false");
  });
});

test("Ctrl+Shift+Space in the textarea toggles dictation", async () => {
  vi.mocked(commands.speechModelStatus).mockResolvedValue({
    installed: true,
    sizeBytes: 59_707_625,
    downloading: false,
  });
  vi.mocked(commands.stopDictation).mockResolvedValue({ text: "hello", limitReached: false });
  const user = userEvent.setup();
  render(<Harness />);
  await act(async () => {});
  const box = screen.getByRole("textbox", { name: "Message" });
  await user.click(box);
  await user.keyboard("{Control>}{Shift>} {/Shift}{/Control}");
  expect(commands.startDictation).toHaveBeenCalledTimes(1);
  await user.keyboard("{Control>}{Shift>} {/Shift}{/Control}");
  await waitFor(() => {
    expect(commands.stopDictation).toHaveBeenCalledTimes(1);
    expect(box).toHaveValue("hello");
  });
});

test("an empty dictation shows its error above the field", async () => {
  vi.mocked(commands.speechModelStatus).mockResolvedValue({
    installed: true,
    sizeBytes: 59_707_625,
    downloading: false,
  });
  vi.mocked(commands.stopDictation).mockResolvedValue({ text: "", limitReached: false });
  const user = userEvent.setup();
  render(<Harness />);
  await act(async () => {});
  const dictate = screen.getByRole("button", { name: "Dictate" });
  await user.click(dictate);
  await user.click(dictate);
  expect(await screen.findByRole("alert")).toHaveTextContent("Didn't catch anything.");
});
