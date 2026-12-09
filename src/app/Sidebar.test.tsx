import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Sidebar } from "./Sidebar";

const noop = () => undefined;

test("sidebar_shows_update_ready_only_when_available", async () => {
  const user = userEvent.setup();
  const onOpenUpdate = vi.fn();

  const { rerender } = render(<Sidebar onNewPage={noop} onOpenSettings={noop} />);
  expect(screen.queryByRole("button", { name: "Update ready" })).not.toBeInTheDocument();

  rerender(<Sidebar onNewPage={noop} onOpenSettings={noop} onOpenUpdate={onOpenUpdate} />);
  const button = screen.getByRole("button", { name: "Update ready" });
  expect(button).toBeInTheDocument();

  await user.click(button);
  expect(onOpenUpdate).toHaveBeenCalled();
});
