# Voice: dictation and read aloud

Date: 2026-12-20. Size: project. Ninth item of the post-1.0 run (thinking, small items, memory, files, pictures, tools, MCP, web search, **voice**, canvas, release). The owner said "just pick and get going", so every choice below is Claude's call.

## Intent

Let people talk to Nart instead of typing, and let them hear a reply. It has to keep Nart's promise: offline by default, with nothing leaving the machine except a one-time model download through the network door.

## Goals

1. **Dictation.** A mic button in the composer records the user's voice. When they stop, the speech is turned into text on this machine and put into the composer. Nothing is sent automatically, so the user can fix mistakes first.
2. **Read aloud.** A speaker button on each reply reads it out with a voice already installed in Windows.
3. **Settings > Voice** has a microphone picker, a reading voice and a reading speed.

## Non-goals

- A hands-free conversation mode (talk, hear the reply, talk again).
- Downloadable neural voices (Piper, Kokoro).
- Live transcription that shows words while you are still speaking.
- Choosing the spoken language. Whisper detects it.
- Keeping recordings. Audio lives in memory only and is dropped after transcription.

## Anti-goals

- Any audio or text sent to a cloud speech service. That includes the webview's `SpeechRecognition`, which goes to Microsoft.
- Dictation that sends the message by itself.
- A mic indicator that stays on after recording stops.

## Spike findings (2026-12-20)

- `whisper-rs 0.16.0` (whisper.cpp in-process) builds on the dev PC with CMake, MSVC 2022 and LLVM's libclang. CI's `windows-latest` image has all three.
- The webview's `navigator.mediaDevices.getUserMedia` fails with `NotSupportedError` inside Nart (WebView2 via wry), even though the permission state is "granted". So recording happens in Rust.
- `cpal 0.18.2` lists both inputs on the dev PC ("Headset Microphone (Realtek(R) Audio)", the default, and "Microphone Array (AMD Audio Device)"). The default jack gave silence: nothing was plugged in. Later attempts returned `DeviceBusy` (`AUDCLNT_E_DEVICE_IN_USE`). That is why a microphone picker and a plain "busy" message are needed. The owner says the mic works in other apps, so a live mic test is still owed.
- `speechSynthesis.getVoices()` in Nart's webview returns Microsoft David, Mark and Zira (en-US), all with `localService: true`, so read aloud needs no download.

## Approaches considered

| Approach | Trade-off | Verdict |
|---|---|---|
| **whisper.cpp in-process (whisper-rs) + cpal recording in Rust** | One more native build step (CMake/libclang). No extra exe for Norton to quarantine and no process lifecycle. Unloaded after idle. | **Chosen** |
| whisper-server.exe sidecar like llama-server | Matches the engine pattern, but adds a second unsigned exe, a fetch script pin, process supervision and an HTTP hop. | Rejected: more moving parts for a 60 MB model |
| Webview recording (getUserMedia + AudioContext at 16 kHz) | Least code, but it doesn't work in Nart's WebView2 (spike). | Rejected |
| Neural TTS (Piper/Kokoro) for read aloud | Better voices, but another sidecar and a 60–300 MB download. | Later, if people ask |

## Design

### Speech model

- `ggml-base-q5_1.bin` (multilingual Whisper base, 5-bit), 59,707,625 bytes, sha256 `422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898`.
- URL pinned to a commit: `https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin`. License MIT.
- Stored in the models folder beside the chat models, like the search model. It is not in `catalog/models.json`.
- Downloaded on first use through `download_file` with a new `Purpose::SpeechModelDownload` (label "Speech model download"). It reports progress, can be cancelled, resumes, and the disk-space check copies the search model's.

### Recording (Rust, `src-tauri/src/voice/record.rs`)

- `cpal` default host. Device = the saved choice (`voice_input_device`, by name), or the host default when unset or missing.
- The device's default input config (any sample format cpal gives: f32, i16 or u16, converted to f32). Channels are averaged to mono and resampled to 16 kHz by linear interpolation when the recording stops.
- At most **120 s**. At the limit, recording stops by itself and the UI is told (`limitReached`).
- Level events (`voice://level`, RMS 0..1, about every 100 ms) drive a small meter on the button.
- The cpal `Stream` is `!Send`. It lives on a dedicated thread that owns it, and stop/cancel go to that thread over a channel. Only one recording at a time. Starting while recording is an error.
- Errors become plain text: no input device → "Nart can't find a microphone. Plug one in or pick one in Settings > Voice."; busy/init failure → "Nart couldn't use the microphone. Another app may be holding it, or Windows may be blocking it (Settings > Privacy & security > Microphone)."

### Transcription (Rust, `src-tauri/src/voice/transcribe.rs`)

- `whisper-rs`, CPU only (default features). The `WhisperContext` is loaded lazily and kept in a `Mutex<Option<Loaded>>` with `last_used`. A watcher unloads it after **120 s** idle (same numbers as the embedder).
- Runs in `spawn_blocking`. Params: greedy best_of 1, `language = "auto"`, no translate, `n_threads = min(available_parallelism, 8)`, no timestamps, suppress blank and non-speech tokens. All print flags off.
- The segments are joined and trimmed. Clips under 0.3 s or silent (peak < 0.01) return empty text without running the model, and the UI says "Didn't catch anything." Whisper's blank-audio placeholders (`[BLANK_AUDIO]`, `(silence)` and other text fully in brackets or parentheses) are removed.
- whisper.cpp logging goes to our log at debug level, not stderr (`whisper_rs::install_logging_hooks` or a no-op trampoline).

### Commands (`src-tauri/src/commands/voice.rs`)

- `speech_model_status() -> SpeechModelStatus { installed, sizeBytes, downloading }`
- `download_speech_model()`, `cancel_speech_model_download()`. Event `voice://model-download` (same shape as `SearchModelDownload`).
- `list_microphones() -> Vec<String>`
- `start_dictation()`: errors if the model is missing or a recording is running.
- `stop_dictation() -> DictationResult { text, limitReached }`: stops, transcribes, drops the audio.
- `cancel_dictation()`: stops and drops the audio without transcribing.
- Event `voice://level { level: f32 }` and `voice://stopped { reason: "limit" }` when the 120 s cap hits.
- Settings keys: `voice_input_device` (string, empty = default), `voice_read_voice` (string, empty = first local en voice), `voice_read_rate` (f32 0.5–2.0, default 1.0). Exposed through `SettingsView`/`SettingsPatch`.
- App exit and "delete everything" unload the model and cancel any recording.

### UI

- **Composer mic button** sits beside the paperclip, with `aria-pressed` and label "Dictate". States:
  - idle: mic icon
  - needs model: the first click shows the add-on prompt above the composer: "To type with your voice, Nart needs a 60 MB speech model. It runs on this computer; your voice never leaves it." [Download] [Not now]. Progress and cancel copy the picture add-on prompt.
  - recording: filled button in the accent colour, a level bar, an elapsed `0:07` and "Stop" as the label. Esc cancels and the button stops.
  - transcribing: spinner, "Writing it down…". The button is disabled.
  - The result is inserted at the caret, with a space before it when the character before the caret isn't whitespace. The textarea gets focus again.
- Shortcut: **Ctrl+Shift+Space** in the composer toggles dictation.
- **Read aloud** on assistant messages, in `msg__actions` beside Copy: a speaker icon, labelled "Read aloud", that turns into "Stop reading" while speaking. One utterance at a time across the app. Starting another reply stops the first, and so does leaving the page.
  - The text is the message markdown with code blocks replaced by "(code)", links turned into their text, markup characters stripped and thinking excluded. Long text is split into sentence chunks of 200 characters or fewer, queued in order, to avoid WebView2's cutoff on long utterances.
  - The chosen voice is the one whose name matches `voice_read_voice`, else the first `localService` voice whose lang starts with "en", else the first voice. Rate = `voice_read_rate`. Only `localService: true` voices are listed and used.
- **Settings > Voice** section:
  - Microphone (System default + names)
  - Speech model row (installed / size / Download / Remove, like the search model row)
  - Reading voice (list)
  - Reading speed (slider 0.5–2.0, step 0.1)
  - A "Test" button that reads a sample sentence

### Privacy and the network log

The only network use is the model download, labelled in the network log. Audio is never written to disk or logged, and transcribed text is not logged.

## Left to the builder

Exact icons (the existing icon set), CSS details within the design tokens, and the test split. UI copy follows the plain voice above and the `impeccable` guidance.

## Proof

- Rust unit tests: resample/downmix, silence/short-clip guard, bracket stripping, the status `installed` exact-size check.
- Transcription test with a WAV made by Windows SAPI ("The quick brown fox jumps over the lazy dog."), `#[ignore]` because it needs the downloaded model.
- Vitest: markdown-to-speech text, chunking, caret insertion.
- Live check (owner's mic): download, dictate, stop, the text appears, Esc cancels, the 120 s cap, the picker switches device, read aloud plays and stops.

## Live check (2026-12-20, debug build)

- Dictate with no model → the prompt with the exact copy; Download fetched and verified the 60 MB model in about 5 s and the prompt closed.
- `transcribes_a_wav` (SAPI clip) passes against the downloaded model: "quick brown fox", 4 s with load.
- Recording from the default microphone in the app works. The first take was room noise and came back as "謝謝大家", a Whisper hallucination, so segments with `no_speech_probability > 0.6` are now dropped. After that, two takes of real room speech were transcribed and inserted at the caret, the second appended with a space.
- Read aloud on a saved reply → speaking, button "Stop reading"/pressed; clicking again stops.
- Settings > Voice lists both microphones and the three Windows voices.
- Not checked live: the 120 s cap, Esc mid-recording, Ctrl+Shift+Space, switching microphones in Settings, and leaving the page while reading.
