import type { TypeSchemaRef } from "../avro.ts";

export type { TypeSchemaRef };

// profile の中身は OpenAPI で schema 化されていないので、画面側で型を定義する。
// juiz v0.0.18 の応答を見て必要な項目だけ書いている。足りない項目は使うときに足す。

/** 説明。{ text } の形と文字列の形がある */
export type Description = { text?: string } | string;

/** profile に共通する項目 */
export interface ObjectProfile {
  identifier?: string;
  type_name: string;
  /** ネームスペースを含まない短い名前 */
  name: string;
  /** ネームスペース(`/` 区切り、空ならルート)。ネームスペース対応前の juiz では無い */
  namespace?: string;
  class_name?: string;
  broker_type_name?: string;
  broker_name?: string;
  description?: Description;
}

/** 引数 */
export interface ArgumentProfile {
  name: string;
  type_name: string;
  default?: unknown;
  description?: Description;
  /** 次の実行で使われる値(p_apply で拘束した値か、押込で届いた値)。値が無ければ無い(#112) */
  value?: unknown;
  /** 型付きの引数の型参照。型なしなら無い */
  schema?: TypeSchemaRef;
}

/** 話題の参照(処理の publishes / subscribes) */
export interface TopicRef {
  /** ネームスペースを含めた名前(robot1/value_topic) */
  name: string;
}

/** 処理の識別に使う項目(接続の両端、実行文脈の対象) */
export interface ProcessRef {
  class_name?: string;
  name: string;
  namespace?: string;
  type_name: string;
  container_name?: string | null;
  broker_name?: string;
  broker_type_name?: string;
}

export interface ProcessProfile extends ObjectProfile {
  arguments?: ArgumentProfile[];
  factory?: string;
  language?: string;
  use_memo?: boolean;
  publishes?: TopicRef[];
  /** 引数名 → 話題 */
  subscribes?: Record<string, TopicRef>;
  container_name?: string | null;
  container_type?: string | null;
  /** 戻値の型の古い書き方。pyjuiz などが埋める */
  outputs?: unknown;
  /** 戻値の型参照(型付きのときだけ、#197) */
  output_schema?: TypeSchemaRef | null;
  /** Composite の式の木とスロット。Composite でなければ無い(#170) */
  composition?: Composition | null;
  /** readonly の容器処理なら true。false なら無い(#377、仕様 transformations.md §14) */
  readonly?: boolean;
  /** 直近の実行が値なしなら true。false なら無い(#646、仕様 conditional-dataflow.md §6) */
  last_output_none?: boolean;
  /** "updated" なら新しい入力がある周期だけ動く。既定(always)なら無い(#647、仕様 conditional-dataflow.md §5) */
  run_on?: "always" | "updated";
}

/** Composite の式の木のノード(子の呼び出し)。profile では正規化され、すべてのノードに args がある */
export interface CompositeNode {
  /** 子の型(type_name) */
  process: string;
  /** 子が容器処理のときに使うスロット名 */
  container?: string;
  /** 子の引数名 → 値 */
  args?: Record<string, CompositeArgument>;
}

/** 公開した引数。文字列(公開名だけ)か { name, default, description } */
export type ExposeSpec = string | { name: string; default?: unknown; description?: string };

/**
 * ノードの引数の値。子の式・定数・公開した引数・match・match の中身の参照のどれか。
 * match の then・default にも使う(expose は来ない)
 */
export type CompositeArgument =
  | CompositeNode
  | { const: unknown }
  | { expose: ExposeSpec }
  | { match: CompositeMatch }
  | { ref: string };

/** match ノード(#721、仕様 composition.md §3.5)。on の値(レコードの union)の枝ごとに式を選ぶ */
export interface CompositeMatch {
  /** 枝を見る子の式 */
  on: CompositeNode;
  /** 枝ごとの式(書いた順) */
  cases: CompositeCase[];
  /** どの case にも当たらない枝のときの式。書かなければ無い */
  default?: CompositeArgument;
}

export interface CompositeCase {
  /** 枝。レコードの完全名か null */
  case: string | null;
  /** 包みを外した中身に付けた名前。書かなければ無い */
  as?: string;
  then: CompositeArgument;
}

/** 式の木の根。ノードか match */
export type CompositeRoot = CompositeNode | { match: CompositeMatch };

export interface Composition {
  /** スロット名 → 容器の型 */
  containers?: Record<string, string>;
  body: CompositeRoot;
}

export type ContainerProcessProfile = ProcessProfile;

export interface ContainerProfile extends ObjectProfile {
  arguments?: ArgumentProfile[];
  /** 生成時に渡した引数 */
  args?: Record<string, unknown>;
  factory?: string;
  language?: string;
  parent_name?: string | null;
  parent_type_name?: string | null;
  /** CompositeContainer のスロット名 → 参照先の容器の識別子。それ以外の容器では無い(#170) */
  slots?: Record<string, string> | null;
  /** Anchor のときだけ。種類と、Periodic なら周期 [Hz](#369) */
  anchor?: AnchorInfo | null;
  /** この容器の位置を取りに来ている別の系(System をまたぐ Transform の子、#416)。いなければ無い */
  remote_children?: RemoteChild[] | null;
  /** 3D モデルのモデル情報(container-model.md §7)。モデルが無ければ null、古い juiz では無い */
  model?: ContainerModelInfo | null;
}

/** juiz_std.model.ContainerModelInfo(container-model.md §8) */
export interface ContainerModelInfo {
  /** glb / gltf / stl / sdf / other */
  format: string;
  media_type: string;
  /** ファイルの大きさ [byte] */
  size: number;
  /** ファイルの SHA-256(16 進、小文字 64 文字) */
  sha256: string;
  file_name: string;
  /** 1 単位を何 m にするか */
  scale: number;
  /** Container の座標から見たモデルの取り付け位置 */
  origin: TransformValue;
  /** ファイルの上の軸: y / z */
  up_axis: string;
  /** 色を持たない形式の表示色("#RRGGBB" / "#RRGGBBAA")。無ければ空 */
  color: string;
}

/** 容器の位置を取りに来ている別の系(transformations.md §19.10) */
export interface RemoteChild {
  /** 取りに来た系の UUID */
  system: string;
  /** 取りに来た系での変換の終点(その系での core の識別子) */
  destinations: string[];
  last_access?: Time | null;
}

/* ---------- Transformations(#366) ---------- */

/** Anchor の種類 */
export interface AnchorInfo {
  kind: "periodic" | "static" | string;
  rate?: number;
}

export interface Vector3 {
  x: number;
  y: number;
  z: number;
}

/** 四元数。並びは (x, y, z, w) */
export interface Quaternion {
  x: number;
  y: number;
  z: number;
  w: number;
}

/** juiz_std.geometry.Pose */
export interface Pose {
  position: Vector3;
  orientation: Quaternion;
}

/** juiz_std.geometry.Transform */
export interface TransformValue {
  translation: Vector3;
  rotation: Quaternion;
}

export interface Time {
  sec: number;
  nanosec: number;
}

/** GET /api/container/pose の戻り値(juiz_std.geometry.PoseStamped)。frame_id は基準の Container */
export interface PoseStamped {
  header: { stamp?: Time; frame_id: string };
  pose: Pose;
}

/** GET /api/transformations/tree の戻り値。pose は根の Anchor から見た位置姿勢、transform は木での親からの Transform */
export interface TransformationsTreeNode {
  identifier: string;
  pose: Pose;
  transform?: TransformValue;
  children: TransformationsTreeNode[];
}

/** System をまたぐ Transform の取り込みの状態(transformations.md §19.10) */
export type RemoteState = "ok" | "stale" | "lost";

/** transform/profile の remote。始点が別の系の Transform にだけ付く */
export interface TransformRemote {
  /** 始点を持つ系の UUID。1 回目が届くまでは null */
  system: string | null;
  rate?: number | null;
  timeout?: number | null;
  state: RemoteState | string;
  /** 最後に取り込めた時刻 */
  last_success?: Time | null;
}

/** GET /api/transform/profile */
export interface TransformProfile {
  identifier: string;
  source: string;
  destination: string;
  transform: TransformValue;
  stamp?: Time;
  remote?: TransformRemote | null;
}

export interface ExecutionContextProfile extends ObjectProfile {
  state?: string;
  rate?: number;
  auto_start?: boolean;
  targets?: ProcessRef[];
}

export type BrokerProfile = ObjectProfile;

/** 話題。中身は type_name が "topic" の処理の profile */
export type TopicProfile = ProcessProfile;

/** system/profile の core_store */
/** 生成器(Factory)の profile。引数は種類ごとの入れ物(given_process_factory など)の中にある */
export interface FactoryProfile {
  type_name: string;
  name?: string;
  identifier?: string;
  language?: string;
  plugin?: { path?: string } | null;
  given_process_factory?: { arguments?: ArgumentProfile[] };
  container_factory?: { arguments?: ArgumentProfile[] };
  container_process_factory?: { arguments?: ArgumentProfile[] };
}

export interface CoreStore {
  /** 生成器。古い juiz では無い */
  process_factories?: FactoryProfile[];
  container_factories?: FactoryProfile[];
  container_process_factories?: FactoryProfile[];
  processes: ProcessProfile[];
  containers: ContainerProfile[];
  container_processes: ContainerProcessProfile[];
  /** EC は識別子をキーにした辞書で返る */
  ecs: Record<string, ExecutionContextProfile>;
  brokers: BrokerProfile[];
  topics: TopicProfile[];
}

/**
 * GET /api/system/profile
 *
 * recursive=true を付けると、subsystems に副系の profile が同じ形で再帰的に入り、
 * 各系が持つ接続が connections に入る(#116)。
 * 付けない(または古い juiz)と、subsystems には副系へ経由する仲介の profile だけが入る。
 */
export interface SystemProfile extends ObjectProfile {
  /** 副系へ経由する仲介の profile だけのときは無い */
  core_store?: CoreStore;
  system_store?: { uuid?: string } & Record<string, unknown>;
  subsystems?: SystemProfile[];
  /**
   * この系を subsystem にしている系。星形につなぐと複数になる(#478)。
   * recursive=true なら subsystems と同じく中身ごと入る(#559)
   */
  mastersystem?: SystemProfile[];
  /** この系が持つ接続。両端が別の系の接続は、両方の系に入る(recursive=true のときだけ) */
  connections?: ConnectionProfile[];
  /** 親の系から副系へ経由する仲介の profile(recursive=true のときだけ) */
  broker_proxy?: ObjectProfile;
  /** 副系の中身を取れなかったときの理由 */
  error?: string;
  /** ほかの所で中身を出した系(輪や、両向きにつながった系)。仲介の profile だけが入る(#559) */
  visited?: boolean;
  /** visited・error のときの、その系の UUID(#559) */
  system_uuid?: string;
}

/** GET /api/connection/profile */
export interface ConnectionProfile {
  identifier?: string;
  arg_name: string;
  connection_type: string;
  source_process_id: ProcessRef;
  destination_process_id: ProcessRef;
  /** 接続の case(上流の union の枝のレコードの完全名)。書いたときだけ(conditional-dataflow.md §10) */
  case?: string;
}

/** GET /api/naming/list の要素。この機械の名前の一覧の登録 1 つ(docs/spec/naming.md §3.2・§9.4) */
export interface NameRegistration {
  format: number;
  name: string;
  /** ルートは "" */
  namespace: string;
  uuid: string;
  pid: number;
  host: string;
  juiz_version: string;
  started_at: string;
  package?: { name?: string; version?: string; kind?: string };
  brokers: { type_name: string; id: string; port?: number }[];
  /** check=true のとき: system/profile に応答したか */
  alive?: boolean;
  machine: string;
}
