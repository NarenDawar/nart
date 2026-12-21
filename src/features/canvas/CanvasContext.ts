import { createContext } from "react";

export interface CanvasActions {
  openInCanvas(title: string, lang: string | null, content: string): void;
  reopen(): void;
}

export const CanvasContext = createContext<CanvasActions | null>(null);
