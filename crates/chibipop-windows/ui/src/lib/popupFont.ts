const DEFAULT_FONT = 'Yu Gothic UI';

/** Returns the font list for a text language. */
export function popupFontFamily(font: string, language: string): string {
  const name = font.replace(/"/g, '').trim();
  const parts = language.toLowerCase().split('-');
  if (parts[0] !== 'zh') return `"${name || DEFAULT_FONT}", "${DEFAULT_FONT}", sans-serif`;
  const traditional = parts.some((part) => ['hant', 'tw', 'hk', 'mo'].includes(part));
  const chinese = traditional
    ? '"Microsoft JhengHei UI", "Microsoft JhengHei"'
    : '"Microsoft YaHei UI", "Microsoft YaHei"';
  const own = name && name.toLowerCase() !== DEFAULT_FONT.toLowerCase() ? `"${name}", ` : '';
  return `${own}${chinese}, sans-serif`;
}
