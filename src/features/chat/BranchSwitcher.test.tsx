import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { BranchSwitcher } from "./BranchSwitcher";

test("branch switcher shows 2 of 3 and calls switchBranch", async () => {
  const user = userEvent.setup();
  const onSwitch = vi.fn();
  render(
    <BranchSwitcher siblings={{ index: 1, count: 3, ids: [10, 11, 12] }} onSwitch={onSwitch} />,
  );
  expect(screen.getByText("2 of 3")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Next version" }));
  expect(onSwitch).toHaveBeenLastCalledWith(12);
  await user.click(screen.getByRole("button", { name: "Previous version" }));
  expect(onSwitch).toHaveBeenLastCalledWith(10);
});

test("branch switcher disables the ends", () => {
  render(
    <BranchSwitcher siblings={{ index: 0, count: 2, ids: [4, 5] }} onSwitch={() => undefined} />,
  );
  expect(screen.getByRole("button", { name: "Previous version" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Next version" })).toBeEnabled();
});
