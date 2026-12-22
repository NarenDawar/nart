# Models

A model is the file that does the writing. Bigger models write better and need more memory. Nart runs GGUF files with llama.cpp.

## Where to find them

Open **Settings, Models**, or pick **Download or manage models** from the model menu under the message box.

- **On this computer** lists the models you have. The one marked **Default** is used for new pages.
- **More models** is a short list chosen for ordinary PCs, with each model's license and size. A badge says how it will run on yours: _Runs well_, _Runs, but slowly_, or _Too big for this PC_.
- **Search Hugging Face** finds GGUF models there and lists their files.
- **Model folder** shows where your models are kept. **Change folder** moves them to another folder, for example a bigger drive.

Downloads can be paused and resumed.

## Choosing a model for a page

The model menu under the message box sets the model for that page. A new page uses the default. Changing the model partway through is fine; the next reply comes from the new one.

## Models that read pictures

The Qwen3.5 models in the library can read pictures. See [Pictures](pictures.md).

## Faster engine for NVIDIA cards

If your PC has an NVIDIA graphics card, **Settings, Advanced** offers **Faster engine for NVIDIA cards**. It is a separate download of a few hundred MB. If it fails to start on your PC, Nart goes back to the standard engine, remembers that, and tells you once. **Try it again** clears that.

## Removing a model

Delete it from **On this computer**. The default model cannot be deleted, so make another one the default first. Pages that used a deleted model keep their text and open read-only until you pick another model.
