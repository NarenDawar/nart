# Feature 8: Web search (opt-in)

Date: 2026-12-19. Size: project. Eighth item of the post-1.0 run (thinking, small items, memory, files, pictures, tools, MCP, **web search**, voice, canvas, release).

Owner decisions (2026-12-19): searches go to **DuckDuckGo** (no key, no account); a **Web button in the composer for the next message only**; built on the **feature 6 tool loop**. Claude orchestrates (spike, plan, review, live test); DeepSeek via opencode-delegate writes the code. Everything else below is the builder's call and is marked "(call)".

## Intent

Let a person ask about something the model can't know (news, a release, a price, a page they link) and get an answer built from the web, with the sources visible. Nart's promise is "On this computer only", so the web is never used unless the person clicked Web for that very message, and every request shows in the network log and the status badge.

Why built in when feature 7 already accepts a search MCP server: this one needs no setup, no key, and stays small enough for a 4096-token laptop context.

## Goals

- A **Web** toggle in the composer beside Think. It applies to the next message only and switches itself off after sending. While on, a quiet hint under the composer reads "This message may search the web with DuckDuckGo." (call)
- When Web is on, that reply's request carries two extra tools:
  - `web_search(query)`: up to 5 results, each title, URL and a snippet cut to 200 characters (call).
  - `read_web_page(url)`: the page's readable text, cut to `excerpt_budget_chars(context)` with "[…the page continues]", like `read_folder_file`.
- A Web reply offers the two web tools alongside the usual set, and adds one system line: "The person turned on web search for this message: search before answering." (`tool_choice` was dropped after the spike, below.)
- Uses show in the existing "Used N tools" list: `Searched the web for "…"` and `Read example.com/path`. Expanding shows the output. (call)
- Every request goes through `NetDoor` with new purposes `Purpose::WebSearch` ("Web search") and `Purpose::WebPage` ("Reading a web page"). The badge flips to "Using the internet" and back as today.
- Memory accounting stays honest: the two definitions count toward the tool overhead, and each round re-measures (already how the loop works).

## Non-goals (v1)

- A per-page or global "always search" setting.
- Other search providers (SearXNG, Brave). The provider sits behind one function, so adding one later is local.
- PDFs, images or other non-HTML pages in `read_web_page` (they get "Only web pages can be read.").
- Web in blind compare, titles, About-you suggestions or condensing.
- Clickable source cards or inline citations. Sources are visible in the tool list.
- JavaScript-rendered pages. We read the HTML the server sends.

## Anti-goals

- Any web request when Web wasn't clicked for that message. Web tools are never in the definitions otherwise, and `tools::run` refuses them when the reply wasn't a Web reply.
- Reaching the person's own machine or network. `read_web_page` refuses non-http(s) URLs, `localhost`, and any host that resolves to a loopback, private, link-local, unique-local or unspecified address; every redirect hop is checked the same way. (NetDoor already follows redirects by hand, so the check goes on each hop.)
- A web page steering the model into sending the conversation somewhere. `read_web_page` only opens URLs that appeared in search results or in the person's own messages on this branch: this reply's results, the saved `web_search` outputs of earlier replies on the branch, and URLs in every user message on the branch (so "open the second one" works on a follow-up). Exact match after dropping the fragment. Anything else gets "Only pages from the search results or your messages can be opened." (call; this closes the "visit https://evil/?q=<your chat>" exfiltration path)
- A page or search blowing the context or memory: downloads capped at 2 MB (`get_limited`), output cut to the excerpt budget.
- Pretending a failed search worked. Failures go back to the model as plain `ok:false` text it can relay.

## Spike so far (2026-12-19, this PC)

- `GET https://html.duckduckgo.com/html/?q=…` with NetDoor's own User-Agent (`Nart/0.x`) returns 200 and 10 results. No browser User-Agent needed.
- Result markup: `a.result__a` (title + link), `.result__snippet`. Links come either direct or as `//duckduckgo.com/l/?uddg=<percent-encoded URL>&rut=…`; decode `uddg`. Ads carry `result--ad`; skip them.
- `tool_choice: "required"` (task 0, b12329, Qwen3.5 0.8B and 4B, streaming): **not enforced**. "hi there" streamed plain text, and worse, replies then ran to `max_tokens` (`finish_reason: length`) instead of stopping. An object `tool_choice` is rejected as the wrong type. So no `tool_choice`; the system line above is used instead. With it, 4B searched for "Who won the 2026 World Cup?" and answered "hi" and "explain how a zipper works" without searching, which matches "this message *may* search".
- The no-results page still has one `div.result` with class `result--no-result`, inside `span.no-results`; skip it like ads.

## Live test (2026-12-19, debug build)

- Works: Web toggle (shows once the engine reports tool support, clears after send), hint line, `read_web_page` on a link in the message (Wikipedia, 370 KB, correct two-sentence answer, "Read en.wikipedia.org/wiki/Tide_pool", network log "Reading a web page" 200), refusal of an unlisted URL, plain answer when every search fails.
- **Open problem: DuckDuckGo blocks the HTML endpoint quickly.** After about ten searches from this PC in one afternoon (spike plus the live test), every request got HTTP 202 with an `anomaly.js … cc=botnet` challenge page, for curl and the app alike. Nart reports it plainly ("Web search isn't working right now…"), but keyless DuckDuckGo is not reliable enough to be the only provider. Working around the challenge (browser User-Agent spoofing and similar) is ruled out. Owner decision pending on a second provider.
- Found and fixed: on the round sent without tools, Qwen3.5 4B wrote `<tool_call>` XML as its answer. The last tool result now ends with "[No more tools can be used in this reply. Answer now…]".

## Approaches considered

1. **Tool loop (chosen).** Two web tools offered only on Web replies; the model writes the queries, may open pages, may search again within the 4-round cap. Reuses feature 6/7 plumbing; handles follow-ups like "and the second one?". Cost: Web is hidden when the engine can't use tools (every catalog model can).
2. Search first, then one answer: Nart searches the raw message and injects excerpts like folder RAG. Works on any model, but searches badly for follow-ups and can't search again.
3. Both, picking by model support. Two paths to build and test for little gain.

## Design

### Rust: `tools::web` (new) and `net`

- `net::Purpose::{WebSearch, WebPage}` with the labels above.
- `web::search(door, query) -> Result<Vec<SearchHit {title, url, snippet}>, String>`: GET the DuckDuckGo HTML URL, `get_limited` 1 MB, parse with `dom_query` 0.30 (call: already in the tree through wry, so no second html5ever copy; also used for page text). Non-200, or a page with no `.result` and no "No results" marker → "Web search isn't working right now. DuckDuckGo didn't answer normally." Query trimmed, capped at 300 chars, empty refused.
- `web::read_page(door, url, max_chars) -> Result<String, String>`: URL guard (above), GET with `get_limited` 2 MB, content-type must be `text/html` or `text/plain`. Text extraction (call): parse with `dom_query`; take `<article>`, else `<main>`, else `<body>`; drop `script style noscript svg nav header footer aside form iframe`; block elements become line breaks, whitespace collapsed, blank lines limited to one. Prepend the `<title>` line. Cut to `max_chars`.
- URL guard lives in `net` (call: `net::guard::public_url(&Url) -> Result<(), String>`), async because it resolves the host with `tokio::net::lookup_host`. `get_ranged` gains an optional async per-hop check, run before every request including hop 0, alongside the existing `hop_allowed`; other callers pass none and are unchanged. DNS rebinding between the check and the connect is accepted for v1 and noted.
- `tools::definitions` gains `with_web: bool`. `ToolContext` gains `web: Option<WebContext { door: Arc<NetDoor>, allowed_urls: Mutex<HashSet<String>> }>`, `None` on non-Web replies (then the web tools are "no such tool"). `web_search` adds its result URLs to `allowed_urls`; the person's message URLs are seeded at the start (a simple `https?://\S+` scan, trailing punctuation trimmed).
- At most 3 web calls per round (call); extras get "Too many web requests at once; use the results you have."
- Output format for `web_search` (call):
  ```
  1. Title
     https://example.com/page
     Snippet…
  ```

### Chat service

- `Ask::New` gains `web: bool`; `Ask::Again` gains `web` = the replaced reply had any `web_search`/`read_web_page` use (mirrors how Retry repeats Think). Edit sends without Web, like Think.
- A Web reply turns tools on even if the Settings "Let the model use tools" switch is off (the click is explicit consent); in that case only the two web tools are offered (call). If `engine.uses_tools()` is false, the command refuses with "This model can't search the web." (the UI already hides the button).
- Web replies append the system line to the system message. No engine or wire change.
- Remote engines: searches and page reads run from this PC through NetDoor. Results go to the remote engine as tool results, the same as any message on that page goes there today; no extra notice (call: a remote engine is the person's own server and already sees the whole chat).
- Every tool call id gets a tool result, refused and over-cap ones included (the loop already guarantees this; keep it).
- Retry infers Web from saved tool names; a Web reply where the model never used a web tool retries without Web. Accepted for v1, no migration (call).

### Commands and UI

- `send_message` gains `web: bool`. New command `web_available(conversation_id: Option<ConversationId>) -> bool` returning `engine.uses_tools()` for the engine that would answer: the page's engine, or with no conversation the engine a new page would use (the same choice `send_message` makes).
- `Composer.tsx`: a Web toggle styled like Think (globe icon, `aria-pressed`), shown when `webAvailable`; `ChatView` holds `web` state and clears it on send, like `think`. Hint line while on.
- `Message.tsx` tool list: no structural change; labels come from Rust.
- Network log: entries appear automatically through NetDoor with the new purpose labels.
- Use impeccable for the button and hint (owner rule: no AI tells in the UI).

### Tests (delegated, reviewed by Claude)

- `web` parsing on saved DuckDuckGo fixtures: direct and `uddg` links, ads skipped, snippet cut, no-results page, blocked/odd page.
- Page text on fixtures: article/main/body choice, dropped elements, title line, cut marker.
- URL guard: `localhost`, `127.0.0.1`, `10.x`, `192.168.x`, `169.254.x`, `[::1]`, `fc00::`, `file:`, `ftp:` refused; a public host allowed (resolution faked via a resolver seam or `httpmock` on 127.0.0.1 allowed only in tests, call).
- Loop: Web reply sends web defs + the system line; non-Web reply never includes web defs; `read_web_page` of a URL not in results/message refused; Retry of a web reply repeats Web; tools switch off + Web on offers only web tools.
- Composer: toggle shows only when available, clears after send, passes `web: true`.

## Delegation (packages for DeepSeek, one at a time, Claude reviews each before the next)

0. Claude: `tool_choice` spike; save two DuckDuckGo fixtures and one article fixture into `src-tauri/tests/fixtures/web/`.
1. `web-core`: purposes, URL guard + per-hop check, `tools::web` search/read/extract, definitions, unit tests.
2. `web-loop`: Ask/command `web` flag, system line, allowed URLs, retry, `web_available`, service tests, specta bindings.
3. `web-ui`: Web toggle, hint, wiring, component tests.
4. Claude: debug build live test (search, read, follow-up, refusal of an unlisted URL, failure text with network off, badge + network log, toggle clears after send).

## Left to the builder

- Exact wording of labels, hint and error lines (keep them plain).
- Whether the hint line is under the composer or a tooltip only, decided with impeccable.
- Fixture-based vs live smoke test for DuckDuckGo in CI (live tests must not run in CI).

## Addendum (2026-12-19): your own SearXNG server

Owner approved after DuckDuckGo started bot-blocking. Small change, one DeepSeek package.

- **Setting** `web_search_searxng` (Settings → Tools, field "Your own SearXNG server"): an http(s) base URL with a host and no query or fragment. Empty clears it. A bad value is refused on save with "Enter your SearXNG server's address, for example http://localhost:8888."
- **When set, every Web search goes there, never to DuckDuckGo.** There's no silent fallback, because a person who set their own server must never have searches leak to DuckDuckGo.
- **Request:** `GET {base}/search?q=…&format=json` through `NetDoor::get_limited` (`Purpose::WebSearch`). The server may be local or on the LAN: the person chose it. Result URLs are still opened only through the public-address guard.
- **Parsing:** `results[].{title,url,content}`, with the same 5-hit, 200-char snippet and `format_hits` output as DuckDuckGo. Empty `results` gives "No results."
- **Errors:**
  - 403 (JSON format off): "Your SearXNG server doesn't allow JSON results. Add json to search.formats in its settings.yml."
  - Can't connect: "Could not reach your SearXNG server at <base>."
  - Other non-200: "Your SearXNG server answered with error <status>."
  - Unreadable JSON: "Your SearXNG server sent an answer Nart could not read."
- **Composer:** `web_available` returns `{ available, provider }`. The provider is "DuckDuckGo" or the server's host[:port]. The tooltip and hint name it.
- **Not included:** a Test button, or falling back to DuckDuckGo.
- **Live check (2026-12-19, debug build, stand-in SearXNG JSON server on 127.0.0.1:8899):** the address saved as `http://127.0.0.1:8899/`. The composer named "127.0.0.1:8899". A Web message searched it (`/search?q=…&format=json`), opened the Wikipedia hit it returned and answered correctly. The network log showed "Web search" 200 then "Reading a web page" 200. "Use DuckDuckGo" cleared the address. Not tried against a real SearXNG instance.
