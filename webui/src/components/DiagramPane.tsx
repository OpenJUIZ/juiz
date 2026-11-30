import {
  MarkerType,
  Panel,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
  type FinalConnectionState,
  type IsValidConnection,
  type NodeChange,
} from "@xyflow/react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { CurvedGrid } from "../diagram/CurvedGrid.tsx";
import { JuizEdgeView, type JuizEdge } from "../diagram/edges.tsx";
import { buildGraph, frameMinWidth, TOOL_HANDLE, type DiagramEdgeKind, type DiagramGraph } from "../diagram/graph.ts";
import { EMPTY_FRAME_HEIGHT, GROUP_PADDING, layoutGraph, type XY } from "../diagram/layout.ts";
import { RETICLE_CLOSE_MS, prefersReducedMotion } from "../diagram/motion.ts";
import { JuizNodeView, SystemFrameView, type JuizNode, type SystemFrameNode } from "../diagram/nodes.tsx";
import { loadPositions, savePositions, type SavedPositions } from "../diagram/positions.ts";
import "../diagram/diagram.css";
import { JuizClient, type ConnectionKind } from "../api/client.ts";
import type { Model, ProcessElement } from "../model.ts";
import { ConnectMenu, type ConnectRequest } from "./ConnectMenu.tsx";
import { ProcessDialog } from "./ProcessDialog.tsx";
import { DiagramActionsContext, type DiagramActions } from "../diagram/actions.ts";

interface Props {
  model: Model | null;
  /** 位置の保存先を接続先ごとに分けるのに使う */
  serverUrl: string;
  selectedKey: string | null;
  onSelect: (key: string | null) => void;
  /** 接続を作った・外した後に、系の様子を取り直す */
  onChanged: () => void;
}

const nodeTypes = { juiz: JuizNodeView, systemFrame: SystemFrameView };

type DiagramFlowNode = JuizNode | SystemFrameNode;

const edgeTypes = { juiz: JuizEdgeView };

/** 矢印の色(diagram.css の線の色と合わせる)。道具リンクは矢印なしで白丸 */
const MARKER_COLOR: Record<DiagramEdgeKind, string | null> = {
  push: "var(--kind-connection)",
  pull: "var(--kind-connection)",
  apply: "var(--kind-connection)",
  instrument: null,
  ec: "var(--kind-ec)",
  publish: "var(--kind-publish)",
  subscribe: "var(--kind-topic)",
};

/** 中央の系の図(#115)。外枠は CenterPane */
export function DiagramPane(props: Props) {
  return (
    <ReactFlowProvider>
      <Diagram {...props} />
    </ReactFlowProvider>
  );
}

/** 引数へつなげる要素(処理と容器処理) */
function asProcess(model: Model | null, key: string | null | undefined): ProcessElement | null {
  const e = key ? model?.elements.get(key) : undefined;
  return e && (e.kind === "process" || e.kind === "containerProcess") ? e : null;
}

/** ポインタの位置(マウスとタッチの両方) */
function pointerOf(event: MouseEvent | TouchEvent): { x: number; y: number } {
  const t = "changedTouches" in event ? event.changedTouches[0] : undefined;
  return t ? { x: t.clientX, y: t.clientY } : { x: (event as MouseEvent).clientX, y: (event as MouseEvent).clientY };
}

function Diagram({ model, serverUrl, selectedKey, onSelect, onChanged }: Props) {
  const { fitView } = useReactFlow();
  const graph = useMemo(() => buildGraph(model?.root ?? null), [model]);

  // 要素と線の顔ぶれが変わったときだけ配置し直す。ポーリングのたびに配置が動かないようにする
  const [structure, setStructure] = useState<DiagramGraph>(graph);
  if (structure.signature !== graph.signature) setStructure(graph);

  const [auto, setAuto] = useState<{ signature: string; positions: Record<string, XY> } | null>(null);
  useEffect(() => {
    let cancelled = false;
    layoutGraph(structure)
      .then((positions) => {
        if (!cancelled) setAuto({ signature: structure.signature, positions });
      })
      .catch((e: unknown) => console.warn("自動配置に失敗しました", e));
    return () => {
      cancelled = true;
    };
  }, [structure]);

  // 初めて配置できたときと、配置し直したときに全体が見えるようにする
  useEffect(() => {
    if (!auto) return;
    const id = window.requestAnimationFrame(() => void fitView({ padding: 0.25, duration: 300 }));
    return () => window.cancelAnimationFrame(id);
  }, [auto, fitView]);

  // 手で動かした位置。接続先ごとに localStorage に保存する
  const [saved, setSaved] = useState<{ serverUrl: string; positions: SavedPositions }>(() => ({
    serverUrl,
    positions: loadPositions(serverUrl),
  }));
  if (saved.serverUrl !== serverUrl) setSaved({ serverUrl, positions: loadPositions(serverUrl) });

  // 選択が外れた要素。照準の輪が閉じるアニメーションの間は、他の要素の下に隠れないよう前に出しておく
  const [lastSelected, setLastSelected] = useState(selectedKey);
  const [closingKey, setClosingKey] = useState<string | null>(null);
  if (lastSelected !== selectedKey) {
    setLastSelected(selectedKey);
    setClosingKey(prefersReducedMotion() ? null : lastSelected);
  }
  useEffect(() => {
    if (!closingKey) return;
    const id = window.setTimeout(() => setClosingKey(null), RETICLE_CLOSE_MS);
    return () => window.clearTimeout(id);
  }, [closingKey]);

  const nodes = useMemo<DiagramFlowNode[]>(() => {
    const elementNodes: JuizNode[] = graph.nodes.map((n) => ({
      id: n.id,
      type: "juiz",
      position: saved.positions[n.id] ?? auto?.positions[n.id] ?? { x: 0, y: 0 },
      data: n.data,
      width: n.width,
      height: n.height,
      // measured を渡さないと、節を作り直すたびに React Flow が取っ手の位置(handleBounds)を捨てて
      // 測り直すまで線を描かない。Safari は同じ要素の ResizeObserver を付け直しても通知しないので、
      // 動かした後に線が消えたままになる(#546)。大きさは決めているので、そのまま measured にする
      measured: { width: n.width, height: n.height },
      selected: n.id === selectedKey,
      // 照準の輪が他の要素の下に隠れないようにする
      zIndex: n.id === selectedKey ? 10 : n.id === closingKey ? 9 : 0,
      // 配置が済むまでは出さない(左上に重なって見えるのを避ける)
      hidden: !saved.positions[n.id] && !auto?.positions[n.id],
    }));
    // 系の枠は、中の要素の今の位置を囲む。要素を枠の外へ動かせば枠が広がる
    const byId = new Map(elementNodes.map((n) => [n.id, n]));
    const frames: SystemFrameNode[] = graph.groups.flatMap((g) => {
      const members = g.members.flatMap((id) => {
        const n = byId.get(id);
        return n && !n.hidden ? [n] : [];
      });
      let box: { x: number; y: number; width: number; height: number };
      if (members.length > 0) {
        const x0 = Math.min(...members.map((n) => n.position.x));
        const y0 = Math.min(...members.map((n) => n.position.y));
        const x1 = Math.max(...members.map((n) => n.position.x + (n.width ?? 0)));
        const y1 = Math.max(...members.map((n) => n.position.y + (n.height ?? 0)));
        box = {
          x: x0 - GROUP_PADDING.side,
          y: y0 - GROUP_PADDING.top,
          width: Math.max(x1 - x0 + 2 * GROUP_PADDING.side, frameMinWidth(g)),
          height: y1 - y0 + GROUP_PADDING.top + GROUP_PADDING.bottom,
        };
      } else {
        const p = auto?.positions[`group:${g.id}`];
        if (!p) return [];
        box = { ...p, width: frameMinWidth(g), height: EMPTY_FRAME_HEIGHT };
      }
      return [
        {
          id: g.id,
          type: "systemFrame",
          position: { x: box.x, y: box.y },
          width: box.width,
          height: box.height,
          measured: { width: box.width, height: box.height },
          data: { name: g.name, isRoot: g.isRoot, isMaster: g.isMaster, via: g.via, error: g.error },
          selected: g.id === selectedKey,
          draggable: false,
          // 枠の中のクリックは下の要素や背景へ通す(見出しだけが受ける。diagram.css)
          style: { pointerEvents: "none" },
          zIndex: -1,
        },
      ];
    });
    return [...frames, ...elementNodes];
  }, [graph, saved, auto, selectedKey, closingKey]);

  // 照準の輪を出している要素(図の要素を選んでいるとき)。ほかを暗くする
  const focusKey = selectedKey && graph.nodes.some((n) => n.id === selectedKey) ? selectedKey : null;

  const edges = useMemo<JuizEdge[]>(() => {
    const byId = new Map(nodes.map((n) => [n.id, n]));
    const centerY = (id: string) => {
      const n = byId.get(id);
      return n ? n.position.y + (n.height ?? 0) / 2 : 0;
    };
    return graph.edges.map((e) => {
      const color = MARKER_COLOR[e.data.kind];
      return {
        id: e.id,
        type: "juiz",
        source: e.source,
        target: e.target,
        // 道具リンクは容器処理の楕円の上か下へ。容器のある側につなぐ
        targetHandle:
          e.data.kind === "instrument"
            ? centerY(e.source) <= centerY(e.target)
              ? TOOL_HANDLE.top
              : TOOL_HANDLE.bottom
            : undefined,
        data: e.data,
        // 選んだ要素につながる線は、ほかを暗くしても明るいままにする
        className: focusKey && (e.source === focusKey || e.target === focusKey) ? "focus-related" : undefined,
        selectable: !!e.selectKey,
        selected: !!e.selectKey && e.selectKey === selectedKey,
        markerEnd: color ? { type: MarkerType.ArrowClosed, color, width: 16, height: 16 } : undefined,
      };
    });
  }, [graph, nodes, selectedKey, focusKey]);

  const onNodesChange = useCallback(
    (changes: NodeChange<DiagramFlowNode>[]) => {
      const moved: SavedPositions = {};
      let dropped = false;
      for (const c of changes) {
        if (c.type !== "position") continue;
        if (c.position) moved[c.id] = c.position;
        if (c.dragging === false) dropped = true;
      }
      if (Object.keys(moved).length === 0 && !dropped) return;
      const positions = { ...saved.positions, ...moved };
      setSaved({ serverUrl: saved.serverUrl, positions });
      // 動かし終えたときだけ保存する
      if (dropped) savePositions(saved.serverUrl, positions);
    },
    [saved],
  );

  // ---- 図の上で接続を作る・外す ----
  const [connectRequest, setConnectRequest] = useState<ConnectRequest | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ error: boolean; text: string } | null>(null);
  useEffect(() => {
    if (!notice) return;
    const id = window.setTimeout(() => setNotice(null), notice.error ? 8000 : 3000);
    return () => window.clearTimeout(id);
  }, [notice]);

  // 線を引いている間、つなげる先(引数のある別の処理・容器処理)の取っ手だけを受け付ける
  const isValidConnection = useCallback<IsValidConnection<JuizEdge>>(
    (c) => c.source !== c.target && (asProcess(model, c.target)?.profile.arguments ?? []).length > 0,
    [model],
  );

  // 処理の出力の取っ手から引いた線を、別の処理の上で離したら、つなぐ引数を選ぶメニューを出す。
  // 取っ手の上でなくても、要素の上で離せばよい
  const onConnectEnd = useCallback(
    (event: MouseEvent | TouchEvent, state: FinalConnectionState) => {
      const source = asProcess(model, state.fromNode?.id);
      if (!source) return;
      const at = pointerOf(event);
      const underPointer = document
        .elementFromPoint(at.x, at.y)
        ?.closest<HTMLElement>(".react-flow__node")
        ?.getAttribute("data-id");
      const destination = asProcess(model, state.toNode?.id ?? underPointer);
      if (!destination || destination.key === source.key) return;
      // 引数の無い処理にはつなげない。メニューを出さずに知らせる
      if ((destination.profile.arguments ?? []).length === 0) {
        setNotice({ error: true, text: `${destination.fullName} には引数が無いので、つなげません` });
        return;
      }
      setNotice(null);
      setConnectRequest({ source, destination, x: at.x, y: at.y });
    },
    [model],
  );

  const createConnection = useCallback(
    (argName: string, connectionType: ConnectionKind, caseName?: string) => {
      if (!connectRequest) return;
      const { source, destination } = connectRequest;
      setBusy(true);
      new JuizClient(serverUrl)
        .connectionCreate(source.identifier, destination.identifier, argName, connectionType, caseName)
        .then(() => {
          setNotice({ error: false, text: `${source.fullName} → ${destination.fullName}.${argName} をつなぎました` });
          setConnectRequest(null);
          onChanged();
        })
        .catch((e: unknown) => setNotice({ error: true, text: `つなげませんでした: ${(e as Error).message}` }))
        .finally(() => setBusy(false));
    },
    [connectRequest, serverUrl, onChanged],
  );
  const closeConnectMenu = useCallback(() => setConnectRequest(null), []);

  // 接続の線を選んで Delete(または Backspace)で外す。入力欄で打っているときは除く
  // 線の「切断」ボタン、または線を選んで Delete から呼ぶ
  const disconnect = useCallback(
    (key: string) => {
      const c = model?.elements.get(key);
      if (c?.kind !== "connection") return;
      new JuizClient(serverUrl)
        .connectionDestroy(c.identifier)
        .then(() => {
          setNotice({ error: false, text: `${c.name} を切断しました` });
          onSelect(null);
          onChanged();
        })
        .catch((err: unknown) => setNotice({ error: true, text: `切断できませんでした: ${(err as Error).message}` }));
    },
    [model, serverUrl, onSelect, onChanged],
  );
  const selectedConnectionKey = selectedKey && model?.elements.get(selectedKey)?.kind === "connection" ? selectedKey : null;
  useEffect(() => {
    if (!selectedConnectionKey) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Delete" && e.key !== "Backspace") return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName))) return;
      e.preventDefault();
      disconnect(selectedConnectionKey);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectedConnectionKey, disconnect]);

  // ---- 照準の輪のメニュー(呼びだし・部分拘束・削除) ----
  const [dialog, setDialog] = useState<{ key: string; mode: "call" | "p_apply" } | null>(null);
  const actions = useMemo<DiagramActions>(
    () => ({
      call: (key) => setDialog({ key, mode: "call" }),
      partialApply: (key) => setDialog({ key, mode: "p_apply" }),
      remove: (key) => {
        const e = model?.elements.get(key);
        if (!e || (e.kind !== "process" && e.kind !== "containerProcess" && e.kind !== "container")) return;
        const kind = e.kind === "containerProcess" ? "container_process" : e.kind;
        new JuizClient(serverUrl)
          .destroy(kind, e.identifier)
          .then(() => {
            setNotice({ error: false, text: `${e.fullName} を削除しました` });
            onSelect(null);
            onChanged();
          })
          .catch((err: unknown) => setNotice({ error: true, text: `削除できませんでした: ${(err as Error).message}` }));
      },
      disconnect,
    }),
    [model, serverUrl, onSelect, onChanged, disconnect],
  );
  const dialogElement = asProcess(model, dialog?.key);
  const closeDialog = useCallback(() => setDialog(null), []);

  const resetLayout = useCallback(() => {
    savePositions(serverUrl, {});
    setSaved({ serverUrl, positions: {} });
    void fitView({ padding: 0.25, duration: 300 });
  }, [serverUrl, fitView]);

  return (
    <DiagramActionsContext.Provider value={actions}>
      <ReactFlow<DiagramFlowNode, JuizEdge>
        className={focusKey ? "diagram-focus" : undefined}
        nodes={nodes}
        edges={edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        onNodesChange={onNodesChange}
        onNodeClick={(_, n) => onSelect(n.id)}
        onEdgeClick={(_, e) => {
          const key = graph.edges.find((g) => g.id === e.id)?.selectKey;
          if (key) onSelect(key);
        }}
        onPaneClick={() => onSelect(null)}
        nodesConnectable
        isValidConnection={isValidConnection}
        onConnectEnd={onConnectEnd}
        connectionRadius={28}
        connectionLineStyle={{ stroke: "var(--kind-connection)", strokeWidth: 2 }}
        elementsSelectable={false}
        minZoom={0.1}
        maxZoom={3}
        colorMode="dark"
        proOptions={{ hideAttribution: true }}
      >
        <CurvedGrid />
        <div className="diagram-vignette" />
        <Panel position="top-right" className="diagram-tools">
          <button type="button" onClick={resetLayout} title="手で動かした位置を消して自動配置に戻す">
            自動配置
          </button>
          <button type="button" onClick={() => void fitView({ padding: 0.25, duration: 300 })}>
            全体
          </button>
        </Panel>
        <Panel position="bottom-left" className="diagram-legend">
          <Legend />
        </Panel>
        {notice && (
          <Panel position="top-center" className={`diagram-notice${notice.error ? " error" : ""}`}>
            <span role="status">{notice.text}</span>
          </Panel>
        )}
      </ReactFlow>
      {connectRequest && (
        <ConnectMenu request={connectRequest} busy={busy} onConnect={createConnection} onClose={closeConnectMenu} />
      )}
      {dialog && dialogElement && (
        <ProcessDialog
          // 別の要素・別の種類で開き直したら、入力を作り直す
          key={`${dialog.key}|${dialog.mode}`}
          element={dialogElement}
          mode={dialog.mode}
          serverUrl={serverUrl}
          onDone={onChanged}
          onClose={closeDialog}
        />
      )}
    </DiagramActionsContext.Provider>
  );
}

const LEGEND: { kind: DiagramEdgeKind; label: string }[] = [
  { kind: "push", label: "押込" },
  { kind: "pull", label: "引込" },
  { kind: "apply", label: "拘束" },
  { kind: "ec", label: "実行" },
  { kind: "publish", label: "発行" },
  { kind: "subscribe", label: "購読" },
  { kind: "instrument", label: "容器" },
];

/** 線の種類の凡例 */
function Legend() {
  return (
    <ul>
      {LEGEND.map((l) => (
        <li key={l.kind}>
          <svg width="28" height="10" aria-hidden="true">
            <line x1="1" y1="5" x2="27" y2="5" className={`dedge dedge-${l.kind}`} />
          </svg>
          {l.label}
        </li>
      ))}
    </ul>
  );
}
