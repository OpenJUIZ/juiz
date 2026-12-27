# 引き継ぎ: webui に miralume を入れ、見た目を選べるようにする

webui の照準(選んだ要素を囲む輪)とメニューを、共通の部品 [miralume](https://github.com/architecttree/miralume)([npm](https://www.npmjs.com/package/miralume)、[マニュアル](https://architecttree.github.io/miralume/)、MIT OR Apache-2.0)に置き換える作業の引き継ぎです。試作はできていて、動くことも確かめました。**実装はこのリポジトリにまだ入っていません。** この文書は、juiz 側で実装するときの出発点です。

2026-12-27 時点。試作は main の 8273b9d(0.12.0)、miralume 0.2.0 が元です。

## 1. 決まっていること

ysuga さんの判断です。

- 照準・開閉するメニュー・枠は、ArchitectTree と同じ miralume の部品を使う。目的は、コード量の節約、再利用によるコードの熟成、使用感の統一、デザインの普及。
- 必要なメニューは juiz に足してよい。
- juiz の元の見た目も残し、使う人が選べるようにする。
- 使う人が色を変えられるようにする。

次は試作での選び方です。画像を見せたうえで「進めましょう」と返事をもらっていますが、個別に確かめたものではありません。

- 初期の見た目は「近未来」。設定での名前は「近未来」と「明朝」。
- 変えられるのは基調の色だけ。種類ごとの色(`--kind-*`)と、状態の色(`--ok`・`--error`)は情報を表すので変えない。
- 同梱フォントと `check:fonts` は「明朝」で使うので残す。

## 2. 始め方

試作のパッチ `juiz-miralume-0.2.0.patch` があります(リポジトリには入れていません。ysuga さんが持っているので、juiz のプロジェクトに添付してもらってください)。同梱フォントの作り直しを含む、試作のすべてです。

```sh
git switch -c <ブランチ> 8273b9d
git apply --3way juiz-miralume-0.2.0.patch
cd webui && npm ci && npm run dev
```

その後で最新の main を取り込みます。パッチが無いときは、§3〜§5 から作り直せます。

```sh
cd webui && npm install --save-exact miralume@0.2.0
```

miralume の本体は素の JavaScript で、React(19)用の部品がそれを包んでいます。juiz では React 用を使います。

```ts
import { Sight, HudSheet, useLeaveGhost, type SightGeometry, type SightMenu } from "miralume/react";
import "miralume/styles.css";
```

読み込み元は `miralume` ではなく **`miralume/react`** です。`miralume` は素の JavaScript 用で、同じ名前の `Sight` でも React の部品ではありません(0.1.0 では `miralume` が React 用でした)。React Flow には依存しないので、juiz の `@xyflow/react` 12 のまま使えます。

## 3. 変えるもの

パスは `webui/` からです。

| ファイル | 内容 |
|---|---|
| `src/main.tsx` | `miralume/styles.css` を **自分の CSS の後** に読む。描画の前に、保存してある見た目を当てる(ちらつかせない) |
| `src/look.ts`(新規) | 見た目(`future` / `classic`)と基調の色。`<html>` の `data-theme` と `data-accent`、`--user-accent` を切り替える |
| `src/settings.ts` | `look`(既定 `future`)と `accent`(`#rrggbb` か null)を足す。形の違う値は既定に戻す |
| `src/components/SettingsDialog.tsx`, `src/App.tsx` | 設定の「見た目」と「基調の色」。選ぶとその場で当て、「取消」で戻す |
| `src/diagram/sight.tsx`(新規) | 選んだ要素の照準。miralume (`miralume/react`)の `Sight` に、場所・メニュー・引数と出力の弧を渡す |
| `src/diagram/nodes.tsx` | 元の照準 `Reticle`・`ReticleMenu` を消す。`src/diagram/motion.ts` も消す |
| `src/components/DiagramPane.tsx` | `ReactFlow` の子に照準を 1 つ置く。つなぐ先を選ぶ状態を足す。背景を見た目で変える |
| `src/components/DialogFrame.tsx`(新規) | ダイアログを miralume の `HudSheet` に入れる。閉じる動きは `useLeaveGhost` |
| `src/components/RemoveDialog.tsx`(新規) | 削除の確認 |
| `src/components/CenterPane.tsx` | 3D は色を初めに 1 回だけ読むので、見た目か色が変わったら `key` で作り直す |
| `src/styles/`, `src/diagram/diagram.css` | 見た目ごとの色と書体、元の目盛り付きの輪 |
| `tests/look.test.ts`(新規) | 色の計算 |
| `README.md` | 設定の表、図の説明、構成 |

`src/diagram/CurvedGrid.tsx` は「明朝」の背景としてそのまま残します。

## 4. 照準とメニュー

`Sight` は図の部品を知りません。画面上の矩形とメニューを渡します。

```tsx
const node = useInternalNode(nodeId);
const [tx, ty, zoom] = useStore((s) => s.transform);
const { x, y } = node.internals.positionAbsolute;

<Sight
  id={nodeId}
  rect={{ x: x * zoom + tx, y: y * zoom + ty, w: node.measured.width * zoom, h: node.measured.height * zoom }}
  view={{ w: width, h: height }}
  left={{ kind: "menu", label: "操作", title: "操作", icon, items, onPick }}
  right={{ kind: "menu", label: "接続", title: "接続の種類", icon, items, onPick }}
  title={{ name, doc }}
  onOpenDetails={onOpenDetails}
  narrow={narrow}
  labels={{ sight: "選んだ要素の操作", details: "性質を開く" }}
>
  {(g, open) => <PortArcs g={g} menuOpen={open !== null} />}
</Sight>
```

- **左のメニュー**: 処理・容器処理は「呼びだし」「部分拘束」「削除…」、容器は「削除…」。ほかの要素には出さない。元の「もう一度押すと削除」は、確認のダイアログに変えた。
- **右のメニュー**: 処理・容器処理で、引数のある別の処理があるときだけ出す。押込・引込・拘束を選ぶ → つなぐ先の処理を押す → 引数を選ぶ(元の `ConnectMenu`)。Esc か背景で取り消す。処理の右端から線を引く元の方法も残す。
- **引数と出力の弧**: `children` で SVG を描く。`g.cx`・`g.cy` が中心、`g.r` が輪、`g.arc` が miralume の外側の弧の半径。弧は `g.arc + 14` に置いた。`open` が null でない間は、開いたメニューと重なる引数の名前を薄くする。
- 要素を動かしている間は照準を出さない。

## 5. 見た目と色

miralume の色は CSS の変数です: `--bg` `--surface` `--text` `--muted` `--border` `--accent` `--accent-text` `--danger` `--neon`。`data-theme="future"` なら miralume の値になります。juiz の元の変数(`--bg-pane`・`--line`・`--text-dim` など)は、ここから取ります。

「明朝」は `data-theme="classic"` として、同じ変数を juiz が決めます。

```css
:root[data-theme="classic"] {
  --bg: #000000;
  --surface: #05080a;
  --text: #e6f1f4;
  --muted: #8aa0a8;
  --border: #1d2a30;
  --accent: #3ee6ff;
  --accent-text: #000000;
  --danger: var(--error);
  --neon: var(--accent);
}
```

- **輪**: 「明朝」では miralume の `.sight-ring` を隠し、元の目盛り付きの輪を `children` で描く。`--neon` を選んだ要素の種類の色にすると、輪・ボタン・引き出し線がその色になる。
- **基調の色**: 選んだときだけ `:root[data-theme][data-accent]` で `--accent`・`--neon` を変え、枠・格子・文字も `color-mix` で同じ色みに寄せる。miralume の指定より詳細度を高くする必要がある。
- **暗い色**: 背景との明るさの比が 4.5 になるまで白を混ぜる。
- **容器の色**: 「近未来」では基調の色と紛れるので、水色(`#3ee6ff`)でなく青(`#4d9bff`)にした。「明朝」は水色のまま。
- **下から出るメニュー**: 携帯の幅では `<body>` の直下に出る。`:root` に `--neon` があればページの色を引き継ぐ。そのため `:root` では上の 9 つの変数を**すべて**決める。

## 6. 確かめたこと

試作のパッチと、npm の miralume 0.2.0 で確かめました。

- `npm ci` の後の `gen:api`(差分なし)・`check:fonts`・`lint`・`typecheck`・`test`(22 件)・`build` がすべて通る。
- pip の juiz-cli 0.12.0 につなぎ、画面から接続の作成(押込)・呼びだし・切断・処理の削除ができる。
- 模擬データで、2 つの見た目と色の変更、設定の取消・保存・読み直し、携帯の幅でのメニューが動く。
- 3D 表示が 2 つの見た目で開く(Anchor の無い系だけ。miralume 0.2.0 にする前に確かめた。3D は miralume を使わない)。

まだ確かめていないこと:

- 本物の juiz での部分拘束、容器の削除、引込と拘束の接続、副系のある系。
- 容器のある 3D 表示の色。
- Safari と Firefox、実際の携帯(Chromium だけで見た)。
- juiz に埋め込んだ `/ui` での表示(開発サーバーで見た)。

## 7. 気をつけること

- 要素を大きく表示すると、照準の左の引数の名前が図の外にはみ出して切れる。試作では直していない。
- 「明朝」で元と違うところ: 操作のボタンは名前の下でなく輪の左右に出る。輪が広がりながら消える動きは無い。携帯の下から出るメニューは miralume の枠のまま。
- 見た目が 2 つあるので、画面を変えたら両方で見る。
- 画面の字を足したら、`npm run fonts:chars` と `scripts/subset-fonts.sh` でフォントを作り直す(試作では「作」「操」などを足した)。
- 部品そのものを直したいときは [miralume](https://github.com/architecttree/miralume) に出す。クラス名と CSS の変数名を保つ約束は、そちらの `docs/design.md` にある。

## 8. 終わりの目安

- 照準とメニューが miralume になり、元の `Reticle` と `ReticleMenu` が消えている。
- 設定で見た目と基調の色を選べて、読み直しても残る。
- webui の CI が通り、`webui/README.md` が新しい画面に合っている。

終わったら、この文書は消してかまいません。
