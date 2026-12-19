import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ConnectionTool, ConnectionView } from "../../ipc/bindings";

const listen = vi.hoisted(() => vi.fn(() => Promise.resolve(() => undefined)));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    listConnections: vi.fn(),
    parseConnections: vi.fn(),
    addConnections: vi.fn(),
    confirmConnection: vi.fn(),
    setConnectionEnabled: vi.fn(),
    setConnectionTool: vi.fn(),
    setToolAlwaysAllow: vi.fn(),
    restartConnection: vi.fn(),
    removeConnection: vi.fn(),
  },
  events: {
    connectionsStatus: { listen },
  },
}));

import { commands } from "../../ipc/bindings";
import { Connections } from "./Connections";

function tool(name: string, extra: Partial<ConnectionTool> = {}): ConnectionTool {
  return {
    name,
    description: "Does something useful.",
    enabled: true,
    alwaysAllowed: false,
    ...extra,
  };
}

function view(overrides: Partial<ConnectionView> = {}): ConnectionView {
  return {
    id: 1,
    name: "files",
    command: "npx",
    args: ["-y", "@modelcontextprotocol/server-filesystem", "C:\\Users\\you\\Documents"],
    envKeys: [],
    commandLine: "npx -y @modelcontextprotocol/server-filesystem C:\\Users\\you\\Documents",
    enabled: false,
    confirmed: true,
    status: { kind: "ready" },
    tools: [tool("list_directory")],
    tokenEstimate: 300,
    ...overrides,
  };
}

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  listen.mockReset().mockImplementation(() => Promise.resolve(() => undefined));
  vi.mocked(commands.listConnections).mockResolvedValue([]);
});

test("empty state, add via paste, shows the command line, then Run it confirms", async () => {
  const user = userEvent.setup();
  const added = view({
    confirmed: false,
    enabled: false,
    status: { kind: "stopped" },
    tools: [],
    tokenEstimate: 0,
  });
  const spec = { name: "files", command: "npx", args: ["-y", "files"], env: {} };
  vi.mocked(commands.parseConnections).mockResolvedValue([spec]);
  vi.mocked(commands.addConnections).mockResolvedValue([added]);
  vi.mocked(commands.confirmConnection).mockResolvedValue(view({ id: 1 }));

  render(<Connections />);
  expect(await screen.findByText("No connections yet.")).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Add a connection" }));
  const add = await screen.findByRole("alertdialog", { name: "Add a connection" });
  const text = JSON.stringify({ mcpServers: { files: { command: "npx", args: ["-y", "files"] } } });
  await user.click(within(add).getByLabelText("Paste a config"));
  await user.paste(text);
  await user.click(within(add).getByRole("button", { name: "Continue" }));

  await waitFor(() => {
    expect(commands.parseConnections).toHaveBeenCalledWith(text);
  });
  expect(commands.addConnections).toHaveBeenCalledWith([spec]);

  const confirm = await screen.findByRole("alertdialog", { name: "Run files?" });
  expect(within(confirm).getByText(added.commandLine)).toBeInTheDocument();
  expect(
    within(confirm).getByText(
      "It runs with your permissions and may use the internet. Only run programs you trust.",
    ),
  ).toBeInTheDocument();

  await user.click(within(confirm).getByRole("button", { name: "Run it" }));
  await waitFor(() => {
    expect(commands.confirmConnection).toHaveBeenCalledWith(1);
  });
});

test("a row shows its tool count and token estimate", async () => {
  vi.mocked(commands.listConnections).mockResolvedValue([
    view({ tools: [tool("a"), tool("b"), tool("c")], tokenEstimate: 900 }),
  ]);
  render(<Connections />);
  expect(await screen.findByText("3 tools · about 900 tokens per message")).toBeInTheDocument();
});

test("the switch turns the connection on or off", async () => {
  const user = userEvent.setup();
  const on = view({ enabled: true });
  vi.mocked(commands.listConnections).mockResolvedValue([on]);
  vi.mocked(commands.setConnectionEnabled).mockResolvedValue({ ...on, enabled: false });
  render(<Connections />);
  const sw = await screen.findByRole("switch", { name: "On" });
  await user.click(sw);
  await waitFor(() => {
    expect(commands.setConnectionEnabled).toHaveBeenCalledWith(1, false);
  });
});

test("Ask again forgets a tool's Always allowed setting", async () => {
  const user = userEvent.setup();
  const allowed = view({ tools: [tool("read_file", { alwaysAllowed: true })] });
  vi.mocked(commands.listConnections).mockResolvedValue([allowed]);
  vi.mocked(commands.setToolAlwaysAllow).mockResolvedValue({
    ...allowed,
    tools: [tool("read_file")],
  });
  render(<Connections />);
  await user.click(await screen.findByRole("button", { name: "Tools and settings" }));
  expect(screen.getByText("Always allowed")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Ask again" }));
  await waitFor(() => {
    expect(commands.setToolAlwaysAllow).toHaveBeenCalledWith(1, "read_file", false);
  });
});

test("Remove asks for confirmation before removing", async () => {
  const user = userEvent.setup();
  const connection = view({ id: 3, name: "notes" });
  vi.mocked(commands.listConnections).mockResolvedValue([connection]);
  vi.mocked(commands.removeConnection).mockResolvedValue(null);
  render(<Connections />);
  await user.click(await screen.findByRole("button", { name: "Tools and settings" }));
  await user.click(screen.getByRole("button", { name: "Remove" }));

  const dialog = await screen.findByRole("alertdialog", { name: "Remove notes?" });
  expect(
    within(dialog).getByText(
      "Nart stops it and forgets its settings. The program itself stays installed.",
    ),
  ).toBeInTheDocument();
  expect(commands.removeConnection).not.toHaveBeenCalled();

  await user.click(within(dialog).getByRole("button", { name: "Remove" }));
  await waitFor(() => {
    expect(commands.removeConnection).toHaveBeenCalledWith(3);
  });
});
