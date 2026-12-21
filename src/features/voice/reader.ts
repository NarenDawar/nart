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

/** The Read aloud state of one reply. The voice and speed are read from
 * the settings at each click, so a change in Settings applies at once. */
export function useReader(id: string): { speaking: boolean; toggle: (markdown: string) => void } {
  const [active, setActive] = useState<string | null>(speakingId);

  useEffect(() => subscribe(setActive), []);

  // Leaving the page stops this reply.
  useEffect(
    () => () => {
      if (speakingId === id) stop();
    },
    [id],
  );

  const speaking = active === id;
  const toggle = useCallback(
    (markdown: string) => {
      if (speaking) {
        stop();
        return;
      }
      const go = (voiceName: string, rate: number) => {
        read(id, markdown, voiceName, rate);
      };
      Promise.resolve()
        .then(() => commands.getSettings())
        .then(
          (s: SettingsView) => {
            go(s.voiceReadVoice, s.voiceReadRate ?? 1);
          },
          () => {
            go("", 1);
          },
        );
    },
    [id, speaking],
  );

  return { speaking, toggle };
}
