import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { AttachmentRef, PictureSize } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: { attachmentPicture: vi.fn() },
}));

import { commands } from "../../ipc/bindings";
import { SentPictures } from "./SentPictures";

const pic = (
  id: number,
  filename: string,
  width: number,
  height: number,
): AttachmentRef & { picture: PictureSize } => ({
  id,
  filename,
  byteSize: 100,
  picture: { width, height },
});

beforeEach(() => {
  vi.mocked(commands.attachmentPicture).mockReset();
  vi.mocked(commands.attachmentPicture).mockImplementation((id, thumb) =>
    Promise.resolve(`data:image/png;base64,${thumb ? "thumb" : "full"}${String(id)}`),
  );
});

test("shows one button per picture, loads its thumbnail and opens a larger view", async () => {
  const user = userEvent.setup();
  render(
    <SentPictures pictures={[pic(101, "one.png", 320, 240), pic(102, "two.png", 100, 100)]} />,
  );
  expect(screen.getByRole("button", { name: "Open one.png" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Open two.png" })).toBeInTheDocument();
  const list = screen.getByRole("list", { name: "Attached pictures" });
  await waitFor(() => {
    expect(list.querySelector('img[src*="thumb101"]')).not.toBeNull();
  });
  const first = list.querySelector('img[src*="thumb101"]');
  expect(first).toHaveAttribute("width", "160");
  expect(first).toHaveAttribute("height", "120");
  expect(commands.attachmentPicture).toHaveBeenCalledWith(101, true);

  await user.click(screen.getByRole("button", { name: "Open one.png" }));
  const dialog = await screen.findByRole("dialog");
  await waitFor(() => {
    expect(dialog).toHaveAttribute("open");
  });
  await waitFor(() => {
    expect(within(dialog).getByAltText("one.png")).toHaveAttribute(
      "src",
      "data:image/png;base64,full101",
    );
  });
  expect(within(dialog).getByText("one.png")).toBeInTheDocument();
  expect(within(dialog).getByRole("button", { name: "Close" })).toBeInTheDocument();
});
