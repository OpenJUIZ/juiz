import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { ecStateLabel } from "../labels.ts";
import { TERMS } from "../terms.ts";
import { TOOL_HANDLE, type DiagramNodeData } from "./graph.ts";

export type JuizNode = Node<DiagramNodeData, "juiz">;

/** 実行文脈の「実行中」の枠の中心の高さ。ここから対象の処理へ矢印を出す */
const EC_RUNNING_Y = 77;

/** 図の要素。種類ごとの図形を描き、選んだ要素の照準は sight.tsx が図の上に重ねる */
export function JuizNodeView({ data, width, height }: NodeProps<JuizNode>) {
  const w = width ?? 0;
  const h = height ?? 0;
  // 処理と容器処理は、右端(出力)から別の処理へ線を引いて接続を作れる
  const connectable = data.kind === "process" || data.kind === "containerProcess";
  return (
    <div className={`dnode dnode-${data.kind}`} style={{ width: w, height: h }}>
      <Handle type="target" position={Position.Left} isConnectable={connectable} isConnectableStart={false} />
      {data.kind === "process" || data.kind === "containerProcess" ? (
        <ProcessShape data={data} w={w} h={h} />
      ) : data.kind === "ec" ? (
        <EcShape data={data} />
      ) : (
        <div className="dnode-box">
          <div className="dnode-name">{data.name}</div>
          {data.kind === "container" && <div className="dnode-type">{data.typeName}</div>}
        </div>
      )}
      {data.kind === "containerProcess" && (
        <>
          {/* 容器からの道具リンクは楕円の上か下につなぐ。左端は引数の入り口と紛れるので避ける */}
          <Handle id={TOOL_HANDLE.top} type="target" position={Position.Top} isConnectable={false} />
          <Handle id={TOOL_HANDLE.bottom} type="target" position={Position.Bottom} isConnectable={false} />
        </>
      )}
      <Handle
        type="source"
        position={Position.Right}
        isConnectable={connectable}
        isConnectableEnd={false}
        title={connectable ? "ドラッグして別の処理につなぐ" : undefined}
        style={data.kind === "ec" ? { top: EC_RUNNING_Y } : undefined}
      />
    </div>
  );
}

function ProcessShape({ data, w, h }: { data: DiagramNodeData; w: number; h: number }) {
  return (
    <>
      <svg className="dnode-shape" width={w} height={h}>
        <ellipse cx={w / 2} cy={h / 2} rx={w / 2 - 2} ry={h / 2 - 2} />
      </svg>
      <div className="dnode-label">
        <div className="dnode-name">{data.name}</div>
        <div className="dnode-type">{data.typeName}</div>
      </div>
    </>
  );
}

function EcShape({ data }: { data: DiagramNodeData }) {
  const states = ["STOPPED", "STARTED"];
  return (
    <div className="dnode-box dnode-ec-box">
      <div className="dnode-ec-head">
        <span className="dnode-name">{data.name}</span>
        {data.rate !== undefined && <span className="dnode-type">{data.rate} Hz</span>}
      </div>
      {states.map((s) => (
        <div key={s} className={`dnode-ec-state${data.state === s ? " current" : ""}`}>
          {ecStateLabel(s)}
        </div>
      ))}
    </div>
  );
}

export interface SystemFrameData extends Record<string, unknown> {
  name: string;
  isRoot: boolean;
  isMaster?: boolean;
  via: string | null;
  error: string | null;
}

export type SystemFrameNode = Node<SystemFrameData, "systemFrame">;

/** 系の破線枠(#116)。見出しだけがクリックを受け、枠の中は下の要素や背景へ通す */
export function SystemFrameView({ data, width, height, selected }: NodeProps<SystemFrameNode>) {
  const term = TERMS[data.isRoot ? "system" : data.isMaster ? "mastersystem" : "subsystem"];
  return (
    <div
      className={`dframe${data.isRoot ? " root" : ""}${data.error ? " error" : ""}${selected ? " selected" : ""}`}
      style={{ width: width ?? 0, height: height ?? 0 }}
    >
      <div className="dframe-head" title={data.error ?? undefined}>
        <span className="dframe-term">{term.ja}</span>
        <span className="dframe-name">{data.name}</span>
        {data.via && <span className="dframe-via">{data.via}</span>}
        {data.error && <span className="dframe-error">取得不可</span>}
      </div>
    </div>
  );
}
