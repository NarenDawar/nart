# About you (memory across pages): design

Date: 2026-12-11. Third round of the post-1.0 feature run.

## Intent

Facts the person approves ("I'm vegetarian", "I write in British English") reach every page, so they stop repeating themselves. Named **About you** in the UI, because "memory" already means the context meter.

## Owner's decisions

- Facts come in two ways, both needing approval: typed in Settings or from "Remember this about you" on one of the person's messages; and a suggestion chip when a message states something about the person.
- One global on/off switch, no per-page opt-out.

## Design

**Storage.** Migration `006`: table `about_facts(id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT NOT NULL, created_at INTEGER NOT NULL)`. Setting `about_you_enabled` (bool, missing = on). Facts live in the encrypted notebook like pages; Delete all data removes them with the database.

**Limits (laptops, 2048–4096 context).** At most 25 facts, each at most 160 characters after trimming, empty refused. Worst case about 1,100 tokens, so the cap is also on the total: at most 1,600 characters together (~400 tokens). A duplicate (same text ignoring case and surrounding spaces) is refused.

**What the model sees.** When on and there are facts, the page's system prompt gets, after a blank line:
```
The person you are talking with told you these things about themselves. Use them when they matter; do not bring them up otherwise.
- I'm vegetarian.
- I write in British English.
```
Facts are listed oldest first. Applied wherever a page's system prompt is used: sending, measuring the memory meter, condensing. Not for titles, Compare, or the suggestion request itself.

**Suggestions.** After a reply completes, if About you is on, there is room for another fact, and the person's message looks like a statement about themselves (a short phrase list: "i'm ", "i am ", "my name is", "call me ", "i prefer", "i like ", "i love ", "i hate ", "i don't eat", "i do not eat", "i live ", "i work ", "i write in", "i always ", "i never ", "from now on", "please always"; case-insensitive, curly apostrophes folded), the active model is asked once (no thinking, temperature 0, at most 40 tokens) to write one lasting fact in the first person, under 15 words, or `NONE`. The result is cleaned (first line, quotes trimmed, at most 160 characters); `NONE`, empty, or a duplicate of a saved fact gives nothing. Otherwise the reply's stream gets a `about` event after `done` (after `title` when both happen). Runs after the page is freed, like titling; never fails a send; skipped while all data is being deleted.

**The chip.** Above the composer: "Remember this about you?" with the fact in an editable field, **Save** and **Not now**. Saving adds it; Not now drops it. Not persisted: switching pages drops it. "Remember this about you" in a sent message's menu opens the same chip, prefilled with the message's first 160 characters.

**Settings, "About you" section** (after Shortcut): the switch "Use what you've told Nart about yourself"; the list of facts, each editable in place and deletable; an "Add a fact" field; a count "12 of 25". Help text says the facts are sent with every page to the model on this computer (or the remote engine when a page uses it).

## Calls made by Claude (owner to check)

- Limits: 25 facts, 160 characters each, 1,600 total.
- The phrase list that triggers a suggestion, and one model call per such message.
- Chip not kept across page switches.
