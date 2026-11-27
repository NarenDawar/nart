import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { CondensedMark } from "./CondensedMark";

test("condensed mark explains and reveals the summary on click", async () => {
  const user = userEvent.setup();
  render(<CondensedMark summary="They want a quiet trip under four hours." />);
  const toggle = screen.getByRole("button", { name: /Earlier messages condensed to make room/ });
  expect(screen.queryByText("They want a quiet trip under four hours.")).not.toBeInTheDocument();
  await user.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByText("They want a quiet trip under four hours.")).toBeVisible();
});
