import { useSyncExternalStore } from "react";

/**
 * Whether a page is writing a reply with the remote engine right now. The
 * page sets it from the moment a send starts until the reply ends; the
 * status bar reads it, so it never says "On this computer only" while a
 * remote reply is on its way, even in the short gaps between the network
 * door's own requests.
 */
const busy = new Set<string>();
const watchers = new Set<() => void>();

function changed() {
  for (const fn of watchers) fn();
}

/** Marks (or clears) one page's remote reply. `key` is any stable id for the page. */
export function setRemoteReply(key: string, inFlight: boolean): void {
  const had = busy.has(key);
  if (inFlight === had) return;
  if (inFlight) busy.add(key);
  else busy.delete(key);
  changed();
}

function subscribe(fn: () => void) {
  watchers.add(fn);
  return () => watchers.delete(fn);
}

const snapshot = () => busy.size > 0;

/** True while any page writes a reply with the remote engine. */
export function useRemoteReplyInFlight(): boolean {
  return useSyncExternalStore(subscribe, snapshot);
}

/** Tests only. */
export function resetRemoteActivity(): void {
  busy.clear();
  changed();
}
