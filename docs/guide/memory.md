# Memory

A model can only keep a certain amount of text in mind at once. This is its context, measured in tokens (roughly three quarters of a word each). A long page eventually needs more than the model can hold.

## The ink line

The line in the left margin of a page fills like ink as the page uses up the model's memory. The message box also shows the share in words, for example "46% memory used".

## When it fills

When a page gets close to full, Nart condenses older messages: it asks the model to summarise them, keeps the summary, and drops the originals from what the model sees. A note on the page marks the spot, "Earlier messages condensed to make room". Your text is never deleted from the page; only the model's view of it gets shorter.

Before that happens the message box says "Memory is getting full. Older messages will be condensed to make room, and nothing is deleted." If an attached file is too big for the page, you see "Try a smaller file, or start a new page."

## Changing the size

Nart picks a context size for each model from your PC's memory. To choose it yourself, open **Settings, Advanced**, turn on **Show advanced settings**, and set **Context size (tokens)**. A preset can also set it. Bigger needs more memory and makes replies start more slowly.

## Files

You can attach text, code or PDF files (up to 20 MB each) with the paperclip, or drop them on the message box. They count against the page's memory like anything you type.
