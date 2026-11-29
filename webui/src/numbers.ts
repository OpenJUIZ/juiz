// 呼び出しフォームの数の入力欄(#683)

/** NaN・無限大を表す文字列。float / double の値に限り辞書でこう書く(datatype.md §4) */
export const NON_FINITE_STRINGS = ["NaN", "Infinity", "-Infinity"];

/** 数の入力欄の文字列を値にする。読めなければ undefined。小数の型は NaN・Infinity・-Infinity も受ける */
export function parseNumberText(text: string, integer: boolean): number | string | undefined {
  const t = text.trim();
  if (!integer && NON_FINITE_STRINGS.includes(t)) return t;
  const n = Number(t);
  if (t === "" || !Number.isFinite(n) || (integer && !Number.isInteger(n))) return undefined;
  return n;
}
