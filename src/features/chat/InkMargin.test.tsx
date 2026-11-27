import { render } from "@testing-library/react";
import { InkMargin } from "./InkMargin";

const fill = (c: HTMLElement) => c.querySelector<HTMLElement>(".ink-margin__fill");

test("ink margin height follows memory fraction", () => {
  const { container } = render(<InkMargin fraction={0.46} state="ok" marks={[]} />);
  expect(fill(container)).toHaveStyle({ height: "46%" });
  expect(container.firstElementChild).toHaveAttribute("data-state", "ok");
});

test("ink margin switches to warning at 0.8", () => {
  const { container } = render(<InkMargin fraction={0.8} state="warn" marks={[]} />);
  expect(container.firstElementChild).toHaveAttribute("data-state", "warn");
});

test("ink margin clamps the fill and draws one mark per condensed note", () => {
  const { container } = render(<InkMargin fraction={1.4} state="warn" marks={[0.2, 0.5]} />);
  expect(fill(container)).toHaveStyle({ height: "100%" });
  const marks = container.querySelectorAll<HTMLElement>(".ink-margin__mark");
  expect(marks).toHaveLength(2);
  expect(marks[0]).toHaveStyle({ top: "20%" });
});
