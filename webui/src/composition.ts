// Composite の式の木を画面に出すための小さな関数(#170、match は #721、仕様 composition.md §8.3)
import type { CompositeArgument, CompositeCase, CompositeMatch, CompositeRoot } from "./api/types.ts";

/** 根・引数の値が match なら、その中身 */
export function matchOf(v: CompositeRoot | CompositeArgument): CompositeMatch | undefined {
  return "match" in v ? v.match : undefined;
}

/** match の 1 行。on・case(書いた順)・default の順に並べる */
export interface MatchItem {
  /** 行の頭(on / case <名前空間を除いた名前> [as <名前>] / default) */
  head: string;
  /** 説明(ツールチップ)。case ならレコードの完全名 */
  title?: string;
  value: CompositeArgument;
}

/** case の行の頭。名前空間を除いた枝の名前(null はそのまま)と、as があれば「as <名前>」 */
export function caseHead(c: CompositeCase): string {
  const name = c.case === null ? "null" : c.case.slice(c.case.lastIndexOf(".") + 1);
  return c.as ? `case ${name} as ${c.as}` : `case ${name}`;
}

export function matchItems(m: CompositeMatch): MatchItem[] {
  const items: MatchItem[] = [{ head: "on", value: m.on }];
  for (const c of m.cases) {
    items.push({ head: caseHead(c), title: c.case ?? undefined, value: c.then });
  }
  if (m.default !== undefined) items.push({ head: "default", value: m.default });
  return items;
}
