import { render, screen } from "@testing-library/react";
import { AppShell } from "./AppShell";
import { Sidebar } from "./Sidebar";
import { StatusBar } from "./StatusBar";
import { Icon } from "../icons";
import { APP_NAME } from "../brand";

test("status bar says on this computer only when idle", () => {
  render(<StatusBar state="idle" />);
  expect(screen.getByText("On this computer only")).toBeInTheDocument();
});

test("status bar says when the internet is in use", () => {
  render(<StatusBar state="network" />);
  expect(screen.getByText("Using the internet")).toBeInTheDocument();
  expect(screen.queryByText("On this computer only")).not.toBeInTheDocument();
});

test("status bar announces changes politely", () => {
  render(<StatusBar state="idle" />);
  expect(screen.getByRole("status")).toHaveAttribute("aria-live", "polite");
});

test("app shell places the sidebar and main slots", () => {
  render(<AppShell sidebar={<p>side slot</p>} main={<p>main slot</p>} />);
  expect(screen.getByText("side slot")).toBeInTheDocument();
  expect(screen.getByRole("main")).toHaveTextContent("main slot");
});

test("sidebar offers a new page button and holds the conversation list slot", () => {
  const onNewPage = vi.fn();
  render(<Sidebar onNewPage={onNewPage}>{<p>list slot</p>}</Sidebar>);
  screen.getByRole("button", { name: "New page" }).click();
  expect(onNewPage).toHaveBeenCalledOnce();
  expect(screen.getByRole("navigation", { name: "Pages" })).toHaveTextContent("list slot");
});

test("settings and the wordmark sit outside the page navigation", () => {
  render(<Sidebar onNewPage={() => undefined} onOpenSettings={() => undefined} />);
  const nav = screen.getByRole("navigation", { name: "Pages" });
  expect(nav).not.toContainElement(screen.getByRole("button", { name: "Settings" }));
  expect(nav).not.toHaveTextContent(APP_NAME);
  expect(screen.queryByRole("paragraph")).not.toBeInTheDocument();
});

test("icons are decorative stroke drawings in the current color", () => {
  const { container } = render(<Icon.Lock />);
  const svg = container.querySelector("svg");
  expect(svg).toHaveAttribute("aria-hidden", "true");
  expect(svg).toHaveAttribute("stroke", "currentColor");
  expect(svg).toHaveAttribute("stroke-width", "1.6");
  expect(svg).toHaveAttribute("fill", "none");
});
