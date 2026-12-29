// 選んだ要素の照準。輪・引き出し線・左右のメニューは miralume のもので、
// ここでは図の要素の場所と、juiz の操作と、引数・出力の弧を渡す。
import type { CSSProperties } from "react";
import { useInternalNode, useStore } from "@xyflow/react";
import { Sight, type SightGeometry, type SightMenu } from "miralume/react";
import type { ConnectionKind } from "../api/client.ts";
import { OUTPUT_NONE_NOTE, formatValue, shortValue } from "../labels.ts";
import { TERMS, type TermKey } from "../terms.ts";
import type { Look } from "../look.ts";
import type { DiagramActions } from "./actions.ts";
import type { ArgInfo, DiagramNodeData, DiagramNodeKind } from "./graph.ts";

const KIND_TERM: Record<DiagramNodeKind, TermKey> = {
  process: "process",
  containerProcess: "containerProcess",
  container: "container",
  ec: "ec",
  topic: "topic",
};

const CONNECTION_KINDS: { key: ConnectionKind; label: string }[] = [
  { key: "push", label: "押込" },
  { key: "pull", label: "引込" },
  { key: "apply", label: "拘束" },
];

const ACTIONS_ICON = "M5 7h14M5 12h14M5 17h14";
const CONNECT_ICON = "M5 12h14M13 6l6 6-6 6";

interface Props {
  nodeId: string;
  data: DiagramNodeData;
  description?: string;
  actions: DiagramActions;
  /** 接続の種類ごとではなく、つなげる先の数。0 なら右のメニューを出さない */
  targets: number;
  onConnect: (kind: ConnectionKind) => void;
  onOpenDetails?: () => void;
  narrow: boolean;
  look: Look;
}

export function NodeSight({ nodeId, data, description, actions, targets, onConnect, onOpenDetails, narrow, look }: Props) {
  const node = useInternalNode(nodeId);
  const [tx, ty, zoom] = useStore((s) => s.transform);
  const width = useStore((s) => s.width);
  const height = useStore((s) => s.height);
  if (!node || node.dragging || node.hidden) return null;
  const { x, y } = node.internals.positionAbsolute;
  const isProcess = data.kind === "process" || data.kind === "containerProcess";

  const items = [
    ...(isProcess
      ? [
          { key: "call", label: "呼びだし" },
          { key: "partialApply", label: "部分拘束" },
        ]
      : []),
    ...(isProcess || data.kind === "container" ? [{ key: "remove", label: "削除…" }] : []),
  ];
  const left: SightMenu | null =
    items.length > 0
      ? {
          kind: "menu",
          label: "操作",
          title: "操作",
          icon: ACTIONS_ICON,
          items,
          onPick: (key) => {
            if (key === "call") actions.call(nodeId);
            else if (key === "partialApply") actions.partialApply(nodeId);
            else actions.remove(nodeId);
          },
        }
      : null;
  const right: SightMenu | null =
    isProcess && targets > 0
      ? {
          kind: "menu",
          label: "接続",
          title: "接続の種類",
          icon: CONNECT_ICON,
          items: CONNECTION_KINDS,
          onPick: (key) => onConnect(key as ConnectionKind),
        }
      : null;

  const kind = TERMS[KIND_TERM[data.kind]].ja;
  const classic = look === "classic";

  return (
    // 元の見た目では、照準を種類の色にする(diagram.css)
    <div className={`sight-scope sight-scope-${data.kind}`}>
      <Sight
        id={nodeId}
        rect={{
          x: x * zoom + tx,
          y: y * zoom + ty,
          w: (node.measured.width ?? 0) * zoom,
          h: (node.measured.height ?? 0) * zoom,
        }}
        view={{ w: width, h: height }}
        left={left}
        right={right}
        title={{
          name: classic ? `${kind} "${data.name}"` : data.name,
          doc: description || (classic ? data.typeName : `${kind} ${data.typeName}`),
        }}
        onOpenDetails={onOpenDetails}
        narrow={narrow}
        labels={{ sight: "選んだ要素の操作", details: "性質を開く" }}
      >
        {(g, open) => (
          <>
            {classic && <DialRing key={nodeId} g={g} />}
            {isProcess && (
              <PortArcs
                g={g}
                menuOpen={open !== null}
                args={data.args ?? []}
                outputConnected={!!data.outputConnected}
                outputNone={!!data.outputNone}
              />
            )}
          </>
        )}
      </Sight>
    </div>
  );
}

/** 角度(度、右が 0 で時計回り)の点 */
function polar(cx: number, cy: number, r: number, deg: number): [number, number] {
  const a = (deg * Math.PI) / 180;
  return [cx + r * Math.cos(a), cy + r * Math.sin(a)];
}

function arcPath(cx: number, cy: number, r: number, from: number, to: number): string {
  const [x0, y0] = polar(cx, cy, r, from);
  const [x1, y1] = polar(cx, cy, r, to);
  return `M ${x0} ${y0} A ${r} ${r} 0 0 1 ${x1} ${y1}`;
}

/** 引き出し線の付け根の角度。元の輪はここから反時計回りに描き始める */
const LEADER_DEG = -50;
/** 目盛りを出し始める時刻と、1 本ずつずらす間隔(ms)。diagram.css の輪を描くアニメーションの後に続ける */
const TICKS_DELAY_MS = 380;
const TICK_STEP_MS = 6;

/** 線を終わりから始まりへ(弧なら反時計回りに)描くための破線。継ぎ目が出ないよう 1 だけ長くとる */
function drawStyle(length: number): CSSProperties {
  const len = length + 1;
  return { strokeDasharray: `${len} ${len}`, ["--draw-length" as string]: `${-len}` };
}

/**
 * juiz の元の照準の輪(#111)。目盛り付きの輪と、内側の点線の輪と、回る 3 本の弧。
 * miralume の輪は隠して(diagram.css)、同じ場所にこれを描く。
 */
function DialRing({ g: { cx, cy, r } }: { g: SightGeometry }) {
  const ticks = Array.from({ length: 36 }, (_, i) => i * 10);
  const spin = r + 9;
  return (
    <g className="dial" aria-hidden="true">
      {/* 円の描き始めは右(0 度)なので、付け根の角度まで回しておく */}
      <circle
        className="dial-ring"
        cx={cx}
        cy={cy}
        r={r}
        transform={`rotate(${LEADER_DEG} ${cx} ${cy})`}
        style={drawStyle(2 * Math.PI * r)}
      />
      <circle className="dial-inner" cx={cx} cy={cy} r={r - 10} />
      {ticks.map((deg) => {
        const [x0, y0] = polar(cx, cy, r, deg);
        const [x1, y1] = polar(cx, cy, r - (deg % 30 === 0 ? 9 : 4), deg);
        const order = ((((LEADER_DEG - deg) % 360) + 360) % 360) / 10;
        return (
          <line
            key={deg}
            className="dial-tick"
            x1={x0}
            y1={y0}
            x2={x1}
            y2={y1}
            style={{ animationDelay: `${TICKS_DELAY_MS + order * TICK_STEP_MS}ms` }}
          />
        );
      })}
      <g className="dial-spin" style={{ transformOrigin: `${cx}px ${cy}px` }}>
        {[0, 120, 240].map((deg) => (
          <path
            key={deg}
            className="dial-arc"
            d={arcPath(cx, cy, spin, deg, deg + 46)}
            style={drawStyle((2 * Math.PI * spin * 46) / 360)}
          />
        ))}
      </g>
    </g>
  );
}

/** 照準の外側の弧から、引数・出力の弧までの隙間 */
const PORT_GAP = 14;
/** 引数の弧を並べる範囲(左側) */
const ARG_SPAN: [number, number] = [128, 232];

/** 弧の塗り分け。接続ありを優先し、未接続で値があれば拘束中 */
function portState(a: ArgInfo): string {
  if (a.connected) return " connected";
  if (a.bound) return " bound";
  return "";
}

function PortArcs({
  g,
  menuOpen,
  args,
  outputConnected,
  outputNone,
}: {
  g: SightGeometry;
  /** 左右のメニューが開いている。重なる名前を引っ込める */
  menuOpen: boolean;
  args: ArgInfo[];
  outputConnected: boolean;
  outputNone: boolean;
}) {
  const r = g.arc + PORT_GAP;
  const [from, to] = ARG_SPAN;
  const seg = args.length > 0 ? (to - from) / args.length : 0;
  return (
    <g className={`sight-ports${menuOpen ? " menu-open" : ""}`}>
      {args.map((a, i) => {
        // 上から宣言の順に並べる(角度は時計回りなので、左側では大きいほど上)
        const a1 = to - i * seg - 2;
        const a0 = to - (i + 1) * seg + 2;
        const [tx, ty] = polar(g.cx, g.cy, r + 12, (a0 + a1) / 2);
        return (
          <g key={a.name} className={`sight-port${portState(a)}`}>
            <path d={arcPath(g.cx, g.cy, r, a0, a1)} />
            <text x={tx} y={ty} textAnchor="end" dominantBaseline="middle">
              {a.name}
              <tspan className="sight-port-type"> {a.typeName}</tspan>
            </text>
            {a.bound && (
              <text className="sight-port-value" x={tx} y={ty + 14} textAnchor="end" dominantBaseline="middle">
                <title>拘束値 {formatValue(a.value)}</title>= {shortValue(a.value)}
              </text>
            )}
          </g>
        );
      })}
      <g className={`sight-port output${outputConnected ? " connected" : ""}${outputNone ? " none" : ""}`}>
        {outputNone && <title>{OUTPUT_NONE_NOTE}</title>}
        <path d={arcPath(g.cx, g.cy, r, -24, 24)} />
        <text x={g.cx + r + 12} y={g.cy} dominantBaseline="middle">
          出力
          {outputNone && <tspan className="sight-port-type"> 値なし</tspan>}
        </text>
      </g>
    </g>
  );
}
