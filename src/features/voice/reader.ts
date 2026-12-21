import { useCallback, useEffect, useState } from "react";
import { commands, type SettingsView } from "../../ipc/bindings";
import { chunks, pickVoice, speechText } from "./speech";

type Listener = (speakingId: string | null) => void;

let speakingId: string | null = null;
let run = 0;
const listeners = new Set<Listener>();

function announce(next: string | null): void {
  if (speakingId === next) return;
  speakingId = next;
  for (const fn of [...listeners]) fn(next);
}

function speech(): SpeechSynthesis | undefined {
  return (window as { speechSynthesis?: SpeechSynthesis }).speechSynthesis;
}

/** Hear when the reader starts or stops. Returns the unsubscribe function. */
export function subscribe(fn: Listener): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

/** Stop whatever reply is being read. */
export function stop(): void {
  run += 1;
  speech()?.cancel();
  announce(null);
}

/** Read `markdown` aloud in sentence chunks, labelling it as `id`. One reply at a time. */
export function read(id: string, markdown: string, voiceName: string, rate: number): void {
  const synth = speech();
  if (synth === undefined) return;
  if (speakingId !== null) stop();
  const parts = chunks(speechText(markdown));
  if (parts.length === 0) {
    announce(null);
    return;
  }
  const current = ++run;
  const getVoices = (synth as Partial<SpeechSynthesis>).getVoices;
  const voices = getVoices !== undefined ? getVoices.call(synth) : [];
  const voice = pickVoice(voices, voiceName);
  announce(id);
  parts.forEach((part, index) => {
    const utterance = new SpeechSynthesisUtterance(part);
    if (voice !== null) utterance.voice = voice;
    utterance.rate = rate;
    if (index === parts.length - 1) {
      const done = () => {
        if (current === run) announce(null);
      };
      utterance.onend = done;
      utterance.onerror = done;
    }
    synth.speak(utterance);
  });
}

interface ReaderPrefs {
  voiceName: string;
  rate: number;
}

function useReaderPrefs(): ReaderPrefs {
  const [prefs, setPrefs] = useState<ReaderPrefs>({ voiceName: "", rate: 1 });

  useEffect(() => {
    let live = true;
    try {
      void Promise.resolve(commands.getSettings()).then(
        (s: SettingsView) => {
          if (live) setPrefs({ voiceName: s.voiceReadVoice, rate: s.voiceReadRate ?? 1 });
        },
        () => undefined,
      );
    } catch {
      // Not inside the app: default voice and speed.
    }
    return () => {
      live = false;
    };
  }, []);

  return prefs;
}

/** The Read aloud state of one reply. */
export function useReader(id: string): { speaking: boolean; toggle: (markdown: string) => void } {
  const [active, setActive] = useState<string | null>(speakingId);
  const prefs = useReaderPrefs();

  useEffect(() => subscribe(setActive), []);

  const speaking = active === id;
  const toggle = useCallback(
    (markdown: string) => {
      if (speaking) stop();
      else read(id, markdown, prefs.voiceName, prefs.rate);
    },
    [id, speaking, prefs.voiceName, prefs.rate],
  );

  return { speaking, toggle };
}
