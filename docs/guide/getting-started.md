# Getting started

## Install

Download `Nart-Setup-x64.exe` from the [latest release](https://github.com/NarenDawar/nart/releases/latest) and run it. It installs for your Windows account only, so it does not ask for an administrator password. Nart needs Windows 10 or 11, 64-bit, and room for one model: about 4 GB for the default one.

The installer is not code signed yet. If Windows says "Windows protected your PC", click **More info**, then **Run anyway**. If your antivirus quarantines `llama-server.exe`, restore it and add an exception for Nart's folder.

## The first run

Setup has five short steps, named across the top of the window.

1. **Welcome.** What Nart is. Press **Get started**.
2. **This PC.** Nart looks at your processor, memory, graphics card and free disk space, and picks the model that should run best. The default is Qwen3.5 4B. It picks Qwen3.5 2B instead when memory is low or there is not enough free disk space for the 4B.
3. **Download.** The model downloads from Hugging Face. You can pause and resume. This is the only time setup uses the internet.
4. **Updates.** Choose whether Nart may check for new versions once a day. It is off unless you turn it on, and you can change it later in Settings, Updates.
5. **Speed check.** Nart loads the model and writes a few lines to time them, so it can tell you how fast replies will be. You can skip this.

## Your first page

Write in the box at the bottom and press Enter (Shift+Enter starts a new line). The reply appears on the page as it is written. Press the stop button to end it early.

Each page is a separate conversation. **New page** in the sidebar starts another, and the list keeps your pages grouped by when you last used them. Right-click a page, or use its **...** button, to rename or delete it. The search box finds pages by title and text.

Under the message box you can switch the model and the preset for the next message. See [Models](models.md) and [Presets](presets.md).

## More you can do

- [Pictures](pictures.md): ask about a screenshot or photo.
- [Projects](projects.md): instructions and a folder of files for a group of pages.
- [Canvas](canvas.md): work on one document beside the chat.
- [Voice](voice.md): dictate, and have replies read aloud.
- [Web](web-search.md): let one message search the web.
- [Connections](connections.md): let the model use other programs.
- [Compare](compare.md): judge two models without knowing which is which.
- [Memory](memory.md), [Privacy](privacy.md) and [a bigger model on another computer](remote.md).

## If something goes wrong

- **"Running on the processor"**: Nart could not use your graphics card, so replies are slower. It still works.
- **The engine closed as soon as it started**: antivirus software is the usual cause. Allow the file named `llama-server` in the folder where Nart is installed, then try again.
- **A reply stopped halfway**: press **Try again** under it.

To report a problem, open Settings, About, press **Copy hardware report**, and paste it into a new issue on GitHub. The report lists your hardware and settings, never your pages, file paths or user name.
