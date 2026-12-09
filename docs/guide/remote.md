# Using a bigger model on another computer

If your PC is slow, Nart can send your messages to an engine running on another computer and show the replies on your page. Your pages stay stored, encrypted, on your PC. Replies are made on that computer, not this one, so only use an engine you trust.

## With the free Kaggle notebook

The repository includes a notebook that runs an engine on Kaggle's free GPUs.

1. Open **Settings, Advanced, Use a bigger model on another computer**.
2. Under **Start the engine on Kaggle**, follow the three steps: copy the Nart notebook to your Kaggle account, turn on **GPU T4 x2** and internet in its settings, and press **Run all**.
3. The notebook prints a **connection code**. Paste it into Nart and press **Connect**.

Once connected, choose the remote engine for a page from the model menu under its message box. Kaggle sessions stop after a while; when that happens Nart says "Your remote engine isn't answering. Start it again, or use this computer."

We have not checked Kaggle's terms for this use. Read them before you rely on it.

## With your own server

Any llama.cpp server works. You can make a connection code yourself: `nart1:` followed by the base64url (no padding) of `{"u":"<address>","k":"<key>"}`, where the address is the server's base URL and the key is its API key. `remote/kaggle/connection-code.md` in the repository has the details.

Nart refuses plain http to a public address. On your local network it warns first ("Connect over plain http?"), because the messages would travel unencrypted.

## Stopping

**Forget this engine** removes its address and key from your PC. Pages that used it keep everything and ask you to switch to a model on this computer.
