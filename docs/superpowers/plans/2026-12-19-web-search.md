# Web Search (Feature 8) Implementation Plan

> **For agentic workers:** Executed with the `opencode-delegate` skill: Claude orchestrates and reviews, DeepSeek (OpenCode Go) writes packages 2–4. Tasks 0, 1 and 5 are Claude's (spike, security code, live test). Steps use checkbox (`- [ ]`) syntax.

**Goal:** A composer Web toggle that lets the next reply search DuckDuckGo and read pages through the existing tool loop.

**Architecture:** Two new tools (`web_search`, `read_web_page`) in `src-tauri/src/tools/web.rs`, offered only on Web replies. Requests go through `NetDoor` with a new public-address guard checked on every hop. The chat service gains a `web` flag on `Ask`, a `tool_choice` on round 1, and an allow-list of openable URLs. The UI adds one toggle beside Think.

**Tech Stack:** Rust (Tauri 2, tokio, reqwest via NetDoor), `dom_query` 0.30 for HTML (already in the tree through wry: no new html5ever copy), React/TS with tauri-specta bindings.

**Spec:** `docs/superpowers/specs/2026-12-19-web-search-design.md`

## Global Constraints

- Search endpoint: `https://html.duckduckgo.com/html/?q=<query>` via GET, NetDoor's own User-Agent.
- Purposes: `Purpose::WebSearch` label `"Web search"`, `Purpose::WebPage` label `"Reading a web page"`.
- Limits: 5 hits, snippet 200 chars, query 300 chars, search body 1 MB, page body 2 MB, 3 web calls per round, page text cut to `excerpt_budget_chars(context)` with `"[…the page continues]"`.
- Page content types accepted: `text/html`, `text/plain` only; else `"Only web pages can be read."`.
- Refusal text for unlisted URLs: `"Only pages from the search results or your messages can be opened."`.
- Search failure text: `"Web search isn't working right now. DuckDuckGo didn't answer normally."`.
- Over-cap text: `"Too many web requests at once; use the results you have."`.
- Engine can't use tools: `"This model can't search the web."`.
- Fallback system line: `"The person turned on web search for this message: search before answering."`.
- All outbound HTTP only through `NetDoor` (CI script `scripts/check-no-direct-http.ps1`).
- Rust builds: `CARGO_TARGET_DIR` = main repo `src-tauri/target`, Strawberry Perl first on PATH (`C:\Strawberry\perl\bin;C:\Strawberry\c\bin`), delegate timeout 45–60 min. One cargo run at a time.
- After scripted edits run `pnpm prettier --write` on touched TS files (CRLF gotcha).
- UI copy plain, no AI tells (impeccable rule).

## Review Focus

1. A page that redirects from a public host to `http://192.168.1.1/` or `localhost` must be refused, not fetched (Task 1 test `redirect_to_local_is_refused`).
2. A search result whose link is a DuckDuckGo `/l/?uddg=` redirect must be opened as its real target, and that real target must be in the allow-list (Task 2 test `uddg_links_are_decoded`; Task 3 test `search_results_unlock_their_pages`).
3. A follow-up "open the second one" on a later Web message must work from the earlier reply's saved results (Task 3 test `earlier_results_on_the_branch_are_openable`).
4. A Web reply with the Settings tools switch off still searches, offering only the web tools (Task 3 test `web_reply_works_with_tools_setting_off`).
5. DuckDuckGo answering with an odd page (rate-limit/"anomaly" HTML, 202, empty) gives the failure text, never an empty "no results" that the model reads as truth (Task 2 test `odd_page_is_a_failure`).

---

### Task 0 (Claude): spike and fixtures

**Files:**
- Create: `src-tauri/tests/fixtures/web/ddg_results.html`, `ddg_no_results.html`, `article.html`
- Modify: spec "Spike so far" section with the result.

- [ ] **Step 1:** Start the bundled llama-server (b12329, `--jinja`, Qwen3.5-4B) and POST a streaming chat with one tool and `"tool_choice":"required"` to "hi". Expected: a `tool_calls` delta. Record pass/fail in the spec.
- [ ] **Step 2:** If it fails, change Task 3 to omit `tool_choice` and always add the fallback system line on Web replies.
- [ ] **Step 3:** Save fixtures: a real results page (with at least one `uddg` link; add one hand-made `result--ad` block), a no-results page, a long article page. Strip anything personal.
- [ ] **Step 4:** Commit `test: web search fixtures and tool_choice spike`.

### Task 1 (Claude, security): public-address guard in NetDoor

**Files:**
- Create: `src-tauri/src/net/guard.rs`
- Modify: `src-tauri/src/net/mod.rs` (Purposes, `is_local_host` reuse, new method, `get_ranged` internals)

**Interfaces:**
- Produces: `pub async fn guard::public_url(url: &Url) -> Result<(), String>`: http/https only; refuses `is_local_host`; resolves `host:port` with `tokio::net::lookup_host` and refuses if any address is local (same rules as `is_local_host`, factored into `fn is_local_ip(IpAddr) -> bool`) or resolution fails.
- Produces: `NetDoor::get_public_limited(&self, url: &Url, purpose: Purpose, max_bytes: usize) -> Result<PublicPage, AppError>` with `pub struct PublicPage { pub status: u16, pub content_type: Option<String>, pub body: Vec<u8> }`. Runs `public_url` before hop 0 and every redirect hop; a refused hop returns `AppError::Network("That address points at this computer or the local network, so it was not opened.")`.
- `get_ranged` keeps its signature; the loop moves into a private `get_ranged_checked(url, purpose, range_from, public_only: bool)`. Other callers unchanged.

- [ ] **Step 1: Failing tests** in `net/guard.rs` and `net/mod.rs` tests: `local_addresses_are_refused` (`http://localhost/`, `http://127.0.0.1/`, `http://10.0.0.5/`, `http://192.168.1.1/`, `http://169.254.1.1/`, `http://[::1]/`, `http://[fc00::1]/`, `file:///c:/x`, `ftp://example.com/` all `Err`); `redirect_to_local_is_refused` (httpmock can't serve a public start, so test the per-hop decision through a `cfg(test)` seam: `get_ranged_checked` takes the check as `&dyn Fn(&Url) -> BoxFuture<Result<(),String>>`, test passes a check that allows the mock host and refuses `192.168.1.1`, mock answers 302 → `http://192.168.1.1/`; assert Err and no second request).
- [ ] **Step 2:** `cargo test -p localchat net::` → FAIL.
- [ ] **Step 3:** Implement as above. Add `Purpose::WebSearch`/`WebPage`.
- [ ] **Step 4:** `cargo test -p localchat net::` → PASS; `cargo clippy` clean.
- [ ] **Step 5:** Commit `feat(net): public-address guard for web reads`.

### Task 2 (DeepSeek package `web-core`): the web tools

**Files:**
- Create: `src-tauri/src/tools/web.rs`
- Modify: `src-tauri/src/tools/mod.rs`, `src-tauri/Cargo.toml` (`dom_query = "0.30"`)

**Interfaces:**
- Consumes: `NetDoor::get_public_limited`, `NetDoor::get_limited`, `Purpose::{WebSearch, WebPage}` (Task 1); `excerpt_budget_chars`.
- Produces (in `tools::web`):
  - `pub struct SearchHit { pub title: String, pub url: String, pub snippet: String }`
  - `pub fn parse_results(html: &str) -> Result<Vec<SearchHit>, String>`: `.result` blocks without class `result--ad`; title/link from `a.result__a`, snippet from `.result__snippet`; links starting `//duckduckgo.com/l/` take the percent-decoded `uddg` param; protocol-relative links get `https:`; max 5; snippet cut to 200 chars. Zero results: `Ok(vec![])` only if the page has the `.no-results` element, else `Err(<search failure text>)`.
  - `pub fn format_hits(hits: &[SearchHit]) -> String`: numbered blocks as in the spec; empty → `"No results."`.
  - `pub fn page_text(html: &str, max_chars: usize) -> String`: title line, then text of `article` else `main` else `body` with `script style noscript svg nav header footer aside form iframe` removed; block elements (`p div li h1-h6 br tr section pre blockquote`) end lines; whitespace collapsed; at most one blank line; cut with `"\n[…the page continues]"`. `text/plain` bodies skip parsing.
  - `pub async fn search(door: &NetDoor, query: &str) -> Result<Vec<SearchHit>, String>`
  - `pub async fn read_page(door: &NetDoor, url: &str, max_chars: usize) -> Result<String, String>`
  - `pub fn definitions() -> Value`: the two OpenAI tool defs. `web_search` description: `"Search the web. Use short keyword queries."`, param `query`. `read_web_page` description: `"Read a web page from the search results or the person's message."`, param `url`.
  - `pub struct WebContext { pub door: Arc<NetDoor>, pub allowed: Mutex<HashSet<String>> }` and `pub fn normalize_url(s: &str) -> Option<String>` (parse with `url`, drop fragment, http/https only).
- In `tools/mod.rs`: `ToolContext` gains `pub web: Option<&'a WebContext>`. `run` handles `web_search` (label `Searched the web for "<query>"`, adds each hit's normalized URL to `allowed`) and `read_web_page` (label `Read <host><path>` via `cut_label`; refuses with the unlisted-URL text if `normalize_url` result not in `allowed`). With `web: None` both are `no_such_tool`.

- [ ] **Step 1: Failing tests** in `tools/web.rs` using Task 0 fixtures (`include_str!("../../tests/fixtures/web/…")`): `parses_results_and_skips_ads` (≤5 hits, none from the ad block, titles non-empty); `uddg_links_are_decoded` (no hit URL contains `duckduckgo.com/l/`, all start `https://`); `snippets_are_cut` (each ≤200 chars); `no_results_page_is_empty_ok`; `odd_page_is_a_failure` (`"<html><body>blocked</body></html>"` → Err with the failure text); `page_text_prefers_article_and_drops_chrome` (no nav/script text, title first line); `page_text_is_cut_with_marker`; `normalize_drops_fragment_and_refuses_other_schemes`. In `tools/mod.rs` tests: `web_tools_are_unknown_without_web_context`; `unlisted_url_is_refused` (WebContext with empty `allowed`, call `read_web_page` → `ok:false`, unlisted text, and no network: use a NetDoor on a temp store).
- [ ] **Step 2:** Run `cargo test -p localchat tools::` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p localchat tools::` → PASS; clippy clean.
- [ ] **Step 5:** Commit `feat(tools): web_search and read_web_page`.

### Task 3 (DeepSeek package `web-loop`): Web replies in the chat service

**Files:**
- Modify: `src-tauri/src/engine/mod.rs` (`ChatRequest.tool_choice`), `engine/wire.rs` (`chat_body`), every `ChatRequest` literal (about_suggest.rs:104, memory.rs:154, service.rs:899, titles.rs:71, compare/run.rs:268, calibrate.rs:56, fake.rs:214, llama.rs:520/804, remote.rs:494, wire.rs tests) with `tool_choice: None`; `chat/service.rs`; `commands/chat.rs`; `lib.rs` (register `web_available`); `src/ipc/bindings.ts` (regenerated).

**Interfaces:**
- Consumes: Task 2 `tools::web::{definitions, WebContext, normalize_url}`, `ToolContext.web`.
- Produces:
  - `ChatRequest.tool_choice: Option<&'static str>`; `chat_body` sets `body["tool_choice"]` only when `Some`.
  - `Ask::New { …, web: bool }`, `Ask::Again { user, think, web }`; `send_message(…, think: bool, web: bool, project, sources)` in service.
  - `PreparedReply::attach_door(&mut self, door: Arc<NetDoor>)`: required for Web replies; commands call it next to `add_connections`.
  - Command `send_message(…, think: bool, web: bool, project_id)`; new command `web_available(conversation_id: Option<ConversationId>) -> Result<bool, AppError>` = `engines.engine_for(conversation_id)?.uses_tools().await`.
- Behaviour (service):
  - Web reply and `!engine.uses_tools()` → `Err` with the can't-search text.
  - Web reply: tools on regardless of `tools_enabled`; definitions = (normal set if `tools_enabled`) + `web::definitions()`; overhead counts that full array. Round 1 request `tools` = `web::definitions()` only, `tool_choice = Some("required")`; later rounds full array, `tool_choice = None`; round 5 unchanged (no tools).
  - Connections are added only when `tools_enabled` (unchanged), and only from round 2 on Web replies.
  - Allowed URLs seeded in `prepare` from `tree::path_to` of the branch: every user message's text (`https?://\S+`, trailing `.,;:!?)]}'"` trimmed, then `normalize_url`) plus the new message text, plus every earlier assistant message's `tool_uses` with name `web_search` (scan their `output` with the same URL regex).
  - More than 3 web calls in one round: the 4th+ get `ok:false` with the over-cap text (still one tool result per call id).
  - Round 1 of a Web reply ends in `StreamEvent::Error` with no tokens: retry that round once with `tool_choice = None` and the fallback system line appended to the system message.
  - `regenerate`: `web = reply.tool_uses.iter().any(|u| u.name == "web_search" || u.name == "read_web_page")`. `edit_message` sends `web: false`.

- [ ] **Step 1: Failing tests** in `chat/service.rs` tests (FakeEngine `with_tools(true)`; no real network, web calls in tests go only to unlisted URLs or are not executed): `web_reply_sends_web_tools_and_required_on_round_one` (requests[0].tools has exactly the two names, `tool_choice == Some("required")`); `later_rounds_get_full_tools_and_no_choice` (round 1 script: a `read_web_page` call to an unlisted URL; round 2: text. Assert requests[1].tool_choice is None and its tools include `calculate`); `plain_reply_never_has_web_tools`; `web_reply_works_with_tools_setting_off` (setting off → requests[0] tools = web only, requests[1] tools = web only); `cannot_search_without_tool_support` (Err text); `search_results_unlock_their_pages` (unit test of the seeding helper `fn allowed_urls(branch: &[Message], new_text: &str) -> HashSet<String>` with an assistant message whose `web_search` output holds a URL); `earlier_results_on_the_branch_are_openable` (same helper, result from two turns back); `fourth_web_call_in_a_round_is_refused`; `regenerate_repeats_web`; `wire.rs`: `chat_body_sends_tool_choice_only_when_set`.
- [ ] **Step 2:** `cargo test -p localchat` → new tests FAIL.
- [ ] **Step 3:** Implement; regenerate bindings (`cargo test -p localchat export_bindings` or the documented command at lib.rs:554).
- [ ] **Step 4:** `cargo test -p localchat` all PASS; `cargo clippy --all-targets -- -D warnings` clean; `pnpm tsc --noEmit` clean.
- [ ] **Step 5:** Commit `feat(chat): web replies through the tool loop`.

### Task 4 (DeepSeek package `web-ui`): the Web toggle

**Files:**
- Modify: `src/features/chat/Composer.tsx`, `Composer.test.tsx`, `ChatView.tsx`, `ChatView.test.tsx`, `useChatStream.ts`, the composer CSS file beside Composer.

**Interfaces:**
- Consumes: `commands.sendMessage(conversationId, parentId, text, attachmentIds, think, web, projectId)`, `commands.webAvailable(conversationId)`.
- Produces: Composer props `web: boolean`, `onWebChange: (on: boolean) => void`, `canUseWeb: boolean`.
- Button beside Think, same class pattern (`composer__web`), `aria-pressed={web}`, label `Web`, title `"Search the web for this message (DuckDuckGo)"`, disabled under the same conditions as Think. When `web` is on, a hint line under the composer: `This message may search the web with DuckDuckGo.`
- `ChatView`: `const [web, setWeb] = useState(false)`; send captures and clears it like `think`; `canUseWeb` from `commands.webAvailable(conversationId)` refetched when the conversation or its model changes; `false` while loading or on error.
- `useChatStream.send(text, chips, think, web)` passes `web` through.

- [ ] **Step 1: Failing tests:** `Composer`: `shows Web only when canUseWeb`, `toggles Web via onWebChange`, `shows the hint while Web is on`. `ChatView`: `sends web=true once then clears it` (mock `commands.sendMessage`, assert 6th arg true on first send, false on second).
- [ ] **Step 2:** `pnpm vitest run src/features/chat` → FAIL.
- [ ] **Step 3:** Implement; `pnpm prettier --write` touched files.
- [ ] **Step 4:** `pnpm vitest run` and `pnpm tsc --noEmit` and `pnpm lint` PASS.
- [ ] **Step 5:** Commit `feat(ui): Web toggle in the composer`.

### Task 5 (Claude): live test and wrap-up

- [ ] **Step 1:** `pnpm tauri build --debug --no-bundle`; run `target/debug/localchat.exe` with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`; drive via the CDP helpers.
- [ ] **Step 2:** Check, with screenshots: Web search answer with "Used N tools" lines; a page read; follow-up "open the second result" with Web on; a message that asks to open an unlisted URL from a page is refused; badge flips and network log shows "Web search"/"Reading a web page"; toggle clears after send; network off → failure text relayed.
- [ ] **Step 3:** impeccable pass over the toggle and hint.
- [ ] **Step 4:** Update memory; ask the owner before pushing.
