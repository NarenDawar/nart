/**
 * The plain message to show for a failed command. Commands reject with
 * `{ kind, message }` (`AppError` in the bindings), whose message is already
 * written for people. Anything else (a JavaScript error, a bare string) gets
 * a generic line, so raw JSON or stack text never reaches the page.
 */
export function errorText(e: unknown): string {
  if (typeof e === "object" && e !== null && "kind" in e && "message" in e) {
    const m = (e as { message: unknown }).message;
    if (typeof m === "string" && m.trim() !== "") return m;
  }
  return "Something went wrong. Try again.";
}
