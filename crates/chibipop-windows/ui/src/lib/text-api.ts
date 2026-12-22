import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { HookStatus } from './types';

export interface TextLine {
  id: number;
  text: string;
}

export interface TextStats {
  game: string | null;
  characters: number;
  seconds: number;
  tracker: HookStatus['tracker'];
  chinese: boolean;
}

export interface PageLine {
  text: string;
  /** Left, top, width, and height of each character in physical pixels. */
  boxes: [number, number, number, number][];
}

export type TextAction = 'ready' | 'open' | 'clear' | 'open-with-games' | 'stay-closed';

export function textAction(action: TextAction): Promise<void> {
  return invoke('text_action', { action });
}

export function textPage(lines: PageLine[], vertical: boolean): Promise<void> {
  return invoke('text_page', { lines, vertical });
}

export function textOnTop(on: boolean): Promise<void> {
  return invoke('text_on_top', { on });
}

export function copyText(text: string): Promise<void> {
  return invoke('copy_text', { text });
}

export function onTextLines(cb: (all: boolean, lines: TextLine[]) => void): Promise<UnlistenFn> {
  return listen<[boolean, TextLine[]]>('text://lines', (e) => cb(...e.payload));
}

export function onTextStats(cb: (stats: TextStats) => void): Promise<UnlistenFn> {
  return listen<TextStats>('text://stats', (e) => cb(e.payload));
}
