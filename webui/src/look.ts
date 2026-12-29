// 画面の見た目と基調の色(設定で選ぶ)。操作とメニューの動きは見た目によらず同じ。
// 見た目ごとの色と書体は styles/theme.css が <html> の data-theme で切り替える。
// 種類ごとの色(--kind-*)と状態の色(--ok・--error)は情報を表すので、基調の色では変えない。
import { createContext } from "react";

/** future は ArchitectTree と同じ miralume の見た目、classic は juiz の元の見た目 */
export type Look = "future" | "classic";

export interface Appearance {
  look: Look;
  /** 基調の色("#rrggbb")。null なら見た目ごとの元の色 */
  accent: string | null;
}

export const LOOKS: { key: Look; label: string }[] = [
  { key: "future", label: "近未来" },
  { key: "classic", label: "明朝" },
];

/** 見た目ごとの元の基調の色と背景。theme.css と miralume の値に合わせる */
export const LOOK_COLORS: Record<Look, { accent: string; bg: string }> = {
  future: { accent: "#22e4ff", bg: "#05070f" },
  classic: { accent: "#3ee6ff", bg: "#000000" },
};

/** 選びやすい色。ほかの色は色の欄から選ぶ */
export const ACCENTS: { color: string; label: string }[] = [
  { color: "#6ea8ff", label: "青" },
  { color: "#b48cff", label: "紫" },
  { color: "#ff8ad8", label: "桃" },
  { color: "#ffa04d", label: "橙" },
  { color: "#5ce6b0", label: "緑" },
  { color: "#d5dee6", label: "銀" },
];

/** 文字として読める明るさの比(WCAG の AA) */
const MIN_CONTRAST = 4.5;

export function isColor(v: unknown): v is string {
  return typeof v === "string" && /^#[0-9a-f]{6}$/i.test(v);
}

function channels(hex: string): number[] {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
}

function luminance(hex: string): number {
  const weights = [0.2126, 0.7152, 0.0722];
  return channels(hex).reduce((sum, c, i) => {
    const v = c / 255;
    return sum + (weights[i] ?? 0) * (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  }, 0);
}

/** 2 色の明るさの比(1〜21) */
export function contrast(a: string, b: string): number {
  const [la, lb] = [luminance(a), luminance(b)];
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

/** 暗い背景の上で読める明るさになるまで、白を混ぜる */
export function readableAccent(color: string, bg: string): string {
  for (let k = 0; k < 1; k += 0.05) {
    const mixed = `#${channels(color)
      .map((c) => Math.round(c + (255 - c) * k).toString(16).padStart(2, "0"))
      .join("")}`;
    if (contrast(mixed, bg) >= MIN_CONTRAST) return mixed;
  }
  return "#ffffff";
}

/** 見た目と基調の色を画面に当てる */
export function applyAppearance({ look, accent }: Appearance): void {
  const root = document.documentElement;
  root.dataset.theme = look;
  // 基調の色を選んだときだけ、枠・格子・薄い文字も同じ色みに寄せる(theme.css)
  root.toggleAttribute("data-accent", accent !== null);
  if (accent === null) root.style.removeProperty("--user-accent");
  else root.style.setProperty("--user-accent", readableAccent(accent, LOOK_COLORS[look].bg));
}

export const LookContext = createContext<Look>("future");
