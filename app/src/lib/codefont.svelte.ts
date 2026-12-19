/** The code font of the diffs, shared by the settings, the zoom keys and the editors. */
export const MIN_SIZE = 8;
export const MAX_SIZE = 32;
export const DEFAULT_SIZE = 12;
export const FALLBACK = '"Cascadia Code", "JetBrains Mono", Consolas, ui-monospace, monospace';

export const codeFont = $state({ family: "", size: DEFAULT_SIZE, ligatures: false });

export const clampSize = (size: number) =>
  Math.min(MAX_SIZE, Math.max(MIN_SIZE, Math.round(size) || DEFAULT_SIZE));

/** Line height of the editors in px; follows the size. */
export const lineHeight = () => Math.round(codeFont.size * 1.5);

export const fontStack = () => {
  const name = codeFont.family.trim().replace(/["\\]/g, "");
  return name ? `"${name}", ${FALLBACK}` : FALLBACK;
};

export function applyCodeFont(
  settings: { code_font?: string; code_font_size?: number; code_ligatures?: boolean } | undefined,
) {
  codeFont.family = settings?.code_font ?? "";
  codeFont.size = clampSize(settings?.code_font_size ?? DEFAULT_SIZE);
  codeFont.ligatures = settings?.code_ligatures ?? false;
}
