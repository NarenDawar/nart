# Presets

A preset is a saved way of talking to the model: a system prompt it reads before every message, and a few settings for how it writes. Pick one for a page from the menu under the message box, next to the model.

## The built-in ones

Nart comes with three presets marked **Built in**: **Balanced**, **Precise** and **Creative**. You cannot edit them. Press **Duplicate** and change the copy instead.

## Making your own

Open **Settings, Presets**, or **Edit presets** from the preset menu. A preset has:

- **A name**, shown in the menu.
- **System prompt**, for example "You are Notes. Answer in short bullet points."
- **Temperature.** Lower keeps replies steady and predictable. Higher makes them more varied. 0 to 2.

**Show advanced** adds Top P, Top K, Min P, Repeat penalty, Longest reply (tokens) and Context size (tokens), each with a one-line note on what it does.

## Sharing

**Export** saves a preset as a small `.json` file. **Import a preset** reads one back. If you already have a preset with that name, the imported one is added as "Name (2)".
