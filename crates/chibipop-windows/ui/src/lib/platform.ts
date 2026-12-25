import type { Bind } from './types';

/** Set once, before the first page renders. */
export const platform = { linux: false, ankiEditFirst: false };

/** The key combination that this platform reads. */
export function chordOf(bind: Bind): string {
  return platform.linux ? bind.linux : bind.windows;
}

export function withChord(chord: string): Partial<Bind> {
  return platform.linux ? { linux: chord } : { windows: chord };
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = document.createElement('textarea');
    area.value = text;
    document.body.append(area);
    area.select();
    const copied = document.execCommand('copy');
    area.remove();
    return copied;
  }
}
