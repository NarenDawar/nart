// Picks the download button for the visitor's system. Without JavaScript the
// page keeps its Windows link, which is right for most visitors.
(() => {
  const ua = navigator.userAgent;
  const platform =
    (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
  const isWindows = /win/i.test(platform) || /Windows/.test(ua);
  const isMac = /mac/i.test(platform) && !/iPhone|iPad/.test(ua);
  if (isWindows) return;

  const button = document.getElementById("download");
  const note = document.getElementById("download-note");
  if (!button || !note) return;
  document.getElementById("signing-note")?.remove();

  if (isMac) {
    button.textContent = "Mac version coming later";
    button.removeAttribute("href");
    button.setAttribute("role", "link");
    button.setAttribute("aria-disabled", "true");
    note.textContent = "Nart runs on Windows for now. ";
    const watch = document.createElement("a");
    watch.href = "https://github.com/NarenDawar/nart";
    watch.textContent = "Watch the repository";
    note.append(watch, " to hear when the Mac version is out.");
  } else {
    note.textContent = "Nart runs on Windows for now: Windows 10 or 11, 64-bit.";
  }
})();
