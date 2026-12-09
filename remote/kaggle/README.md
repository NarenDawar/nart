# Run a bigger model on Kaggle for Nart

This folder holds a Kaggle notebook that turns a free Kaggle session (two T4 graphics cards) into a bigger model that Nart can use. Nart does not know anything about Kaggle. It connects to a llama.cpp server through a **connection code**, so the same code works for any computer that runs the same server.

> **Unverified until the owner runs it once.** The notebook, this guide and the sizes, times and Kaggle behaviour in them were written and checked by reading and by tests. Nobody has run the notebook on Kaggle yet. Treat everything below as a best guess until that first real run.

## Three steps

These match the steps shown in Nart's Settings, Advanced, "Use a bigger model on another computer".

1. **Copy the Nart notebook to your Kaggle account.** Download `nart-remote-engine.ipynb` from this folder. On Kaggle choose Create, New Notebook, then File, Import Notebook.
2. **In its settings, turn on GPU T4 x2 and internet.** Open Session options in the right-hand panel. Set Accelerator to GPU T4 x2 and turn Internet on. Kaggle may ask you to verify your phone number before it allows either.
3. **Press Run all, then paste the connection code it prints into Nart.** The first run downloads the engine and a model (about 22 GB for the default), so give it a while. The last cell prints one line that starts with `nart1:`. Paste it into Nart under Connect.

A Kaggle session stops after a few hours at most. Start the notebook again for a new code.

## What to expect

- The notebook stops with a plain message if a GPU or the internet is missing, and the message says what to switch on.
- Every download (the engine, the tunnel program and the model) is pinned to an exact version and checked against a checksum. A file that fails its check is deleted, never used.
- Before it prints the code, the notebook asks its own engine the questions Nart will ask, and checks that it refuses requests without the key.
- The cell with the code keeps running so the engine stays alive. Press Stop (or close the session) to turn the engine off.

## Who can see your messages

- **Cloudflare**, the tunnel provider. The notebook uses a Cloudflare quick tunnel, which needs no account. Your messages and the replies travel through Cloudflare's servers, and the encryption ends there, so Cloudflare can technically read them, along with the key.
- **Google**, which runs Kaggle. The engine runs on a machine Google controls. Google can technically see everything that happens in the session: your messages, the replies and the key. Anything the notebook prints or saves is stored on Kaggle too.
- **Your internet provider** can see that you talk to Cloudflare, not what you say.
- **Hugging Face and GitHub** see the downloads of the model and the programs, not your messages.
- **Nobody else** can use your engine without the key. The address is random but should not be treated as secret. The key is.

Your pages stay stored, encrypted, on your own computer. Only the messages of a page you choose to run on the remote engine are sent.

## The connection code is a secret

The code holds the engine's key. Anyone who has the code while the engine is running can use your engine, and the model can read whatever they send.

The notebook cannot guarantee that the code stays out of everything Kaggle saves. It does what it can:

- The code is printed once, in the live output, and the box clears itself after 10 minutes. A save made after that holds only a note. **A save made while the code is on screen holds the code, and Kaggle's own tools can also keep the screen as it was.**
- If you start the notebook as a saved run (Save Version, then Save & Run All), it detects that and does not print the code. It relies on the `KAGGLE_KERNEL_RUN_TYPE` setting that Kaggle puts in the environment, which is unverified. If that setting is not there, the notebook cannot tell.
- The key is new for every session and stops working when the session ends, so a code left in an old saved version is useless once that session is over.

So: **do not save, share or publish a version of the notebook while it is running.** Use Run all in the editor, paste the code into Nart, and leave the notebook alone.

## Rules and limits

- **Kaggle's terms apply.** Nart has not checked whether Kaggle's terms allow this. Kaggle can close accounts that break its terms. Read them and accept the risk, and use the notebook within them. Nart is not responsible for what happens to your Kaggle account.
- **A session lasts at most 12 hours.** After that the engine disappears and the next message from Nart fails with a plain message.
- **The free GPU quota is 30 GPU hours a week**, shared with everything else you run on Kaggle. Time spent downloading and loading the model counts.
- **Replies may not stream.** Cloudflare says its quick tunnels do not support streaming (server-sent events), and Nart streams every reply. Step 6 asks for a short streamed reply through the tunnel and warns you if the pieces arrive all at once instead of one by one. If it warns, replies still arrive, but they may appear all at once, and Nart gives up on a silent wait after about 120 seconds, so a very long reply could be cut off. This is unverified until the owner runs the notebook once.
- Kaggle may also stop an idle session sooner. The running last cell is meant to count as activity, which is unverified.

## What the notebook runs

| Piece                    | Pinned version                                                                          | Source                                                 |
| ------------------------ | --------------------------------------------------------------------------------------- | ------------------------------------------------------ |
| llama.cpp                | tag `b13083`, commit `866dc60a3b378e4e40460cddd2fd59deb2e79205`                         | GitHub release and git ref, 2026-12-08                 |
| llama.cpp release binary | `llama-b13083-bin-ubuntu-cuda-12.8-x64.tar.gz` and its CUDA runtime bundle, with sha256 | GitHub release digests, both re-checked by downloading |
| cloudflared              | `2026.12.0`, `cloudflared-linux-amd64`, with sha256                                     | GitHub release digest, re-checked by downloading       |
| Models                   | revisions and sha256 in the notebook                                                    | Hugging Face model API, 2026-12-08                     |

The default model is **Qwen3.5 35B-A3B (Q4_K_M)**. The other choices are Qwen3.5 27B (Q4_K_M) and Qwen3.5 9B (Q8_0) for a quick first test. All are Apache-2.0. The notebook explains the choice, and you switch by changing `MODEL_ID` in step 3.

The engine is started with `--alias <name>` so Nart sees the model's own name (for example `qwen3.5-35b-a3b-q4km`) and two different models never look the same to it. It also runs with `--api-key`, on `127.0.0.1` only, with `-ngl 99 -np 1 --jinja --no-webui`, split across both GPUs by layer. Nart needs these endpoints, which this version of llama.cpp serves by default: `/props`, `/v1/models`, `/tokenize`, `/apply-template` and `/v1/chat/completions`.

## If something goes wrong

- **"This session has no GPU" or "has 1 GPU".** Set Accelerator to GPU T4 x2 in Session options and press Run all again.
- **"Cannot reach github.com" or "huggingface.co".** Turn Internet on in Session options.
- **The engine stops while starting and the log mentions memory.** Set `MODEL_ID` in step 3 to a smaller model.
- **Installing llama.cpp takes a long time.** If the system is too old for the release binary, the notebook builds the pinned version from source. Expect roughly 15 to 25 minutes (a guess).
- **Nart says the engine is not reachable.** The session may have ended. Run the notebook again and paste the new code.

## For whoever updates the pins

The pinned values live in three cells of the notebook: `LLAMA` (step 2), `MODELS` (step 3) and `CLOUDFLARED` (step 6). To update one, read the new sha256 from the release or from the Hugging Face API, never from memory, and run `python -m pytest remote/kaggle`. The connection code format is defined in `connection-code.md`, which Nart's own parser also tests against. Do not change version 1 of that format.
