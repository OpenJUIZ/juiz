# Composition(Composite Process / CompositeContainerProcess)仕様

- 状態: 確定(C0、issue #165、2026-10-25)。§3.5 の `match` ノードは条件付きデータフロー Step 6.0(#719、2026-12-01)で足し、Step 6.1(#720)で SDK と core に実装し、Step 6.2(#721)で CLI と管理画面に表示した。計画はプロジェクトの計画書 composite-match-plan.md(2026-12-01 確定)
- 親 issue: #164。計画と経緯はプロジェクトの計画書 composition-plan.md(2026-10-25 確定)にある
- この文書は C1〜C4(#166〜#169)の実装の基準になる。実装で仕様を変えるときは、同じ PR でこの文書を直す
- 「しなければならない」「エラーにする」は必須の規則、「してよい」は任意を表す

## 1. 目的と用語

複数の Process を、中身の関数を変えずに **1 つの Process としてまとめる**ことを Composition と呼ぶ。

| 用語 | 意味 |
|---|---|
| Composite | Composition で作った Process の型(Factory)。conf の `composites:` で定義する |
| Composite Process | Container を含まない Composite のインスタンス。外からは普通の Process |
| CompositeContainerProcess | ContainerProcess を含む Composite のインスタンス。CompositeContainer を Container に持つ普通の ContainerProcess |
| CompositeContainer | スロット名から既存の Container インスタンスへの参照を束ねた Container |
| 子 | Composite の式の木に現れる Process / ContainerProcess の型(Factory)。**子のインスタンスは作らない** |
| 根 | 式の木の一番外側の子。Composite の戻り値は根の戻り値 |
| ノード | 式の木の中の 1 つの子の呼び出し |
| match | 式の木の中で、レコードの union(datatype.md §3.5)の値の枝ごとに、次に評価する式を選ぶ節(§3.5) |
| 枝 | レコードの union の値が、どのレコードか(または null か)。`case` で書く |
| スロット | CompositeContainer の中の名前付きの Container 参照 |

例(Rust サンプル `opencv_capture_oneshot.conf` の 3 つの Process を 1 つにまとめた形):

```text
capture_gray_save(cc: CompositeContainer{camera, fs}, path)
  = filesystem_imwrite(cc.fs,
        img = cv_cvt_color(img = video_capture_readandget(cc.camera), code = "BGR2GRAY"),
        filename = path)
```

## 2. 基本方針

1. Composite は **Factory(型)として登録する**。インスタンスは今の `ProcessImpl` そのもので、inlets / outlet / 接続 / memo / EC への bind / p_apply / Topic / ブローカー越しの呼び出しをそのまま使う。新しい Process 実装は作らない。
2. 子の関数は変えない。子の Factory の本体関数を取り出して合成する。子のインスタンスは作らず、システムにも登録しない。
3. 式は**木**に限る。各ノードの戻り値は親の引数 1 つにだけ入る。同じ部分式の共有(DAG)は対象外(§13)。例外は `match` の `on` の値で、`as` で名前を付けると、その枝の中の何か所にでも `ref` で渡せる(§3.5)。
4. 子の間は `Capsule` で値を渡す(汎用経路)。シリアライズの省略は Composite 専用には作らず、遅延評価(#3、L0〜L3)で行う。
5. 定義は conf から始める。実行中の juiz にはブローカー API / CLI で足せる(C7、§8.4)。言語側の書き方は後の Step。

## 3. Composite の定義(conf の `composites:`)

### 3.1 形

`composites:` は conf の最上位のキーで、Composite の定義の配列である。

```yaml
composites:
  - type_name: capture_gray_save          # 必須。新しい Factory の type_name
    description: "1 枚撮ってグレーにして保存する"   # 任意
    containers:                           # 任意。CompositeContainer のスロット: スロット名 → Container の type_name
      camera: video_capture
      fs: filesystem
    body:                                 # 必須。式の木の根のノード
      process: filesystem_imwrite
      container: fs                       # 子が ContainerProcess のときに必須。スロット名
      args:
        img:
          process: cv_cvt_color
          args:
            img: { process: video_capture_readandget, container: camera }
            code: { const: "BGR2GRAY" }
        filename: { expose: path }
```

| キー | 必須 | 内容 |
|---|---|---|
| `type_name` | 必須 | Composite の型名。既にある ProcessFactory / ContainerProcessFactory の `type_name` と重なったらエラー(今の `ProcessFactoryOfSameTypeNameAlreadyExistsError` などと同じ扱い) |
| `description` | 任意 | 説明。省略時は空 |
| `containers` | 任意 | スロットの宣言。スロット名 → Container の `type_name`。スロット名は `validate_name` の規則(空でない、`/` `:` `|` を含まない)に従う |
| `body` | 必須 | 根のノード(§3.2)か `match`(§3.5) |

- `containers` が空か省略で、木に ContainerProcess を含まないものは **Composite Process の型**(ProcessFactory)として登録する。
- `containers` が 1 つ以上あるものは **CompositeContainerProcess の型**(ContainerProcessFactory、Container の型は `composite_container`)として登録する。
- 宣言したスロットを木のどこでも使っていなければエラーにする(書き間違いを見つけるため)。
- 定義の形が違う(知らないキー、必須のキーがない、引数の値の形が違う)ときは `JuizError::InvalidSettingError` にする。エラーには `composites[<配列の位置>]` を付ける。

### 3.2 ノードと引数

ノードは子の呼び出しで、次のキーを持つ。

| キー | 必須 | 内容 |
|---|---|---|
| `process` | 必須 | 子の Factory の `type_name`。ProcessFactory か ContainerProcessFactory(子の manifest に `container_type` があれば ContainerProcess として扱う) |
| `container` | 子が ContainerProcess のとき必須 | 使うスロット名。スロットの Container の型と、子の Container の型が一致しなければエラー。子が普通の Process なのに書いたらエラー |
| `args` | 任意 | 子の引数名 → 引数の値(下の 3 種のどれか) |

`args` の各値は、次のどれか 1 つのキーだけを持つオブジェクトでなければならない(0 個や 2 個以上はエラー。`process` の形は `container`・`args` を一緒に持てる)。

| 形 | 意味 |
|---|---|
| `{ process: ..., container: ..., args: ... }` | 子の式(ノード)。その戻り値をこの引数に渡す |
| `{ const: <値> }` | 定数で拘束する。Composite の引数としては公開しない。定義時に子の引数の型と照合し(`type_check`。子の引数が型付きなら datatype.md §4 の規則でも。§3.4)、合わなければエラー |
| `{ expose: <公開名> }` または `{ expose: { name: <公開名>, default: <値>, description: <説明> } }` | Composite の引数として公開する(§4)。`default` と `description` は任意 |
| `{ match: { on: ..., cases: [...], default: ... } }` | 枝ごとに選んだ式の値をこの引数に渡す(§3.5) |
| `{ ref: <名前> }` | `match` の `case` で `as` に付けた名前の値(包みを外した中身)を渡す(§3.5.3)。その `case` の `then` の下でだけ書ける。公開しない |

- `args` に**書かなかった子の引数は、元の名前のまま公開する**(`{ expose: <元の名前> }` と同じ)。
- 子の manifest にない引数名を `args` に書いたらエラー。
- 子の Factory は**同じ juiz プロセスに登録された Factory**でなければならない。副系(subsystem)やブローカー越しの Factory は使えない(本体関数を取り出せないため)。
- 子に Container を含まない Composite を使ってよい(入れ子)。この場合、子の Composite は他の子と同じく 1 つの Factory として扱う。
- 子に CompositeContainerProcess の型(スロットを持つ Composite)を使うことは、最初の段階ではエラーにする(スロットの受け渡しの規則が要るため。§13)。
- `composites:` の中では、**先に定義した Composite だけ**を子に使える。後ろの定義や自分自身を参照したらエラー(循環を作れないようにするため)。

### 3.3 conf の読み込み順

1. `plugins:`(子の Factory の読み込み)
2. `composites:`(配列の順に 1 つずつ Factory を登録)
3. `processes:`、`containers:`(今のまま)
4. `composite_containers:`(§7。参照先の Container が出来てから作る)
5. 以降は今のまま(brokers、subsystems、ecs、connections)

### 3.4 型の検査(C8 #172)

Composite を定義するとき(conf・実行時の定義 C7 とも)に、子の型参照(datatype.md §6 の `schema` / `output_schema`)を使って次を検査する。どれも定義時のエラーで、何も登録しない。

1. **子の戻り値と親の引数。** 式の木のノードごとに、子の `output_schema`(writer)と、その戻り値を受ける親の引数の `schema`(reader)を、接続時と同じ `juiz_core::types::check_connectable` で比べる(datatype.md §7)。
   - 同じ(完全名と指紋が一致)・互換(指紋は違うが §7.2 の規則で読める)なら定義できる。互換のときは値が辞書を通る(遅延評価では codec 経由、lazy-evaluation.md)。
   - 互換でなければ `CompositeManifestInvalidError` にする。`path` は受ける側の引数の位置(`body.pose` など、§6)で、元の `TypeIncompatibleError`(writer・reader・型の中の位置・理由)はその下(anyhow の context)に残る。
   - どちらかが型なし(今の `Object` など)なら比べない。いつでも組める。
2. **`const` の値。** 子の引数が型付きなら、値を datatype.md §4 の規則で型と照らし合わせる。`const` は渡す値そのものなので、`null` も検査する(省略可能な型でなければエラー)。`image` は検査しない。
3. **`expose` の `default`。** 子の引数が型付きなら、引数の `default` と同じ規則(datatype.md §6。`null` は省略可能でない型なら「既定値なし」、`image` は検査しない)で照らし合わせる。
4. **同じ公開名にまとめる引数の型。** §4 の規則 3 に加えて、型付きの引数どうしは型の識別子(完全名と指紋)が同じでなければエラー(互換でもまとめない。1 つの値を両方に渡すため)。一方が型なしなら、公開引数は型付きの方の型参照を持つ。
5. **`match`。** §3.5.4 の規則で `on`・`case`・`ref` を検査し、match の結果の型を決める。match を親の引数に渡すときは、その結果の型を writer として 1 と同じく `check_connectable` で比べる。`ref` を親の引数に渡すときは、その `case` のレコードを writer として比べる。

Composite の manifest は、公開引数の `schema` を子の引数から、`output_schema` を根の子(根が match なら match の結果の型、§3.5.4)から引き継ぐ(§8.2)。入れ子の Composite を子にしたときも、その `output_schema` で 1 を検査する。

- Composite の中では値なしの規則を使わない(conditional-dataflow.md §4.8)ので、1 の比較で W が `T?`、R が `U`(省略不可)は今のとおり互換でない(conditional-dataflow.md §4.7)。結果が省略可能になる match(§3.5.2)を省略不可の引数に渡すときは、`default` を書くか、全部の枝を書く。

### 3.5 match(条件付きデータフロー Step 6、#650)

接続の `case`(conditional-dataflow.md §10)の Composite 版で、1 回の `call` の中で、レコードの union の枝ごとに次に評価する式を選ぶ。

```yaml
composites:
  - type_name: patrol_relocalize
    body:
      match:
        on:                                  # 枝を見る式(レコードの union を返す子)
          process: decide_action
        cases:
          - case: examples.navigation.Relocalize
            as: r                            # 包みを外した中身に名前を付ける
            then:
              process: relocalize            # relocalize(r: Relocalize) -> Pose
              args: { r: { ref: r } }
          - case: examples.navigation.Hold
            then: { const: null }
        # null の枝は書いていない → この Composite の結果は null
```

`decide_action` の戻り値が `union { null, Relocalize, Hold }` なら、この Composite の `output_schema` は `Pose?` になる。外側の接続から見ると null は値なし(conditional-dataflow.md §4.1)なので、Relocalize の周期だけ下流が動く。

#### 3.5.1 形

`match` は 1 つのキー `match` だけを持つオブジェクトで、その値は次のキーを持つ。

| キー | 必須 | 内容 |
|---|---|---|
| `on` | 必須 | 枝を見る値。子の式(`{ process: ..., container: ..., args: ... }`)だけ。`const`・`expose` は型が決まらないので書けない。`ref` は包みを外したレコードで union でないので書けない。`match` も書けない(範囲を絞るため。§13) |
| `cases` | 必須 | 1 つ以上の `case` の配列。空ならエラー |
| `default` | 任意 | どの `case` にも当たらない枝(null を含む)のときに評価する式。形は `then` と同じ |

`cases` の各要素は次のキーを持つ。

| キー | 必須 | 内容 |
|---|---|---|
| `case` | 必須 | 枝。レコードの完全名(文字列)か `null` |
| `as` | 任意 | 包みを外した中身に付ける名前。`validate_name` の規則に従う。`case: null` には書けない(エラー) |
| `then` | 必須 | この枝のときに評価する式。`{ process: ... }`・`{ match: ... }`・`{ const: <値> }`・`{ ref: <名前> }` のどれか。`expose` は書けない(エラー。§13) |

- `cases` を配列にするのは、`null` をオブジェクトの鍵にできない(YAML の `null:` は文字列にならない)ためと、表示の順番を保つため。
- `match` は根(`body`)、ノードの `args` の値、`then`・`default` の中(入れ子)に書ける。
- 知らないキー、必須のキーがない、値の形が違うときは、§3.1 と同じく `JuizError::InvalidSettingError` にする。
- `containers` で宣言したスロットは、どれかの枝で使っていれば「使っている」とする(§3.1)。

#### 3.5.2 当てはまらない枝

`on` の値の枝が `cases` にも `default` にも無いときは、match の結果は **null** になる(エラーにしない)。接続の `case` で「合わない枝は値なし」としたのとそろえる。

- そのため、書いていない枝が 1 つでもあれば、match の結果の型は省略可能(`T?`)になる(§3.5.4)。
- 全部の枝(省略可能な union なら `null` も)を `cases` に書いたか、`default` を書いたときは、当てはまらない枝はない。

#### 3.5.3 中身の参照 `ref`

- `case` に `as: <名前>` を書くと、`on` の値の**包みを外した中身**(その枝のレコードの辞書)に名前が付く。その `case` の `then` の下(入れ子のノードの `args`・入れ子の match を含む)で、引数の値・`then` に `{ ref: <名前> }` と書いて、その値を渡せる。
- 名前が見えるのは、その `case` の `then` の下だけ。別の `case`・`default`・match の外からは参照できない(エラー)。
- 外側の match で見えている名前と同じ名前を、入れ子の match の `as` に付けたらエラーにする(名前を隠さない)。並んだ別々の `case` が同じ名前を使うのはよい。
- `on` は 1 回だけ評価し、`ref` を何か所に書いても同じ値を渡す。式の木の中で値を共有するのはここだけ(§2 の 3)。
- `ref` は公開引数にならない(§4)。
- フィールドを取り出す書き方(`ref: r.hint`)は無い(§13)。フィールドが要るときは、取り出す Process を子に置く。

#### 3.5.4 型の検査

どれも定義時のエラーで、`JuizError::CompositeManifestInvalidError` にする(`path` は §6 の match の位置)。

1. **`on` の型。** `on` の子の `output_schema` がレコードの union(省略可能な union を含む、datatype.md §3.5)でなければエラー。型なしもエラー(枝を確かめられないため。接続の `case` と同じ、conditional-dataflow.md §10.4)。
2. **`case` の枝。** `case` の完全名が `on` の union の枝になければエラー。`case: null` は `on` が省略可能な union のときだけ書ける。同じ枝を 2 回書いたらエラー。全部の枝を `cases` に書いた上の `default` もエラー(書き間違いを見つけるため)。
3. **`ref` の型。** その `case` のレコード。受ける引数とは §3.4 の 1 と同じく `check_connectable` で比べる。
4. **match の結果の型。** 各 `then`・`default` の型を次のように決める。
   - 子の式: 子の `output_schema`(型なしもありうる)。
   - `ref`: その `case` のレコード。
   - 入れ子の match: その結果の型(この規則で決める)。
   - `const`: 型を持たない(下の照らし合わせだけをする)。

   そのうえで、次の順に結果の型を決める。
   - 型なしの子(`output_schema` を持たない子、入れ子の match の結果が型なしのものを含む)が 1 つでもあれば、結果は型なし。他の型との比較も `const` の検査もしない。
   - 型付きのものが無い(`const` だけ)なら、結果は型なし。
   - 型付きのものどうしは、同じ型(完全名と指紋が一致)でなければエラー。ただし `T?` と `T` は同じとみなし、結果を `T?` にそろえる。互換(datatype.md §7.2)でもまとめない(呼び手から見た戻り値の型が 1 つに決まらないため)。`void`(`null` 型)の子も、`void` の子とだけ同じ型とみなす。
   - 結果の型はその型 `T`(か `T?`)。`const` の値は `T` と datatype.md §4 の規則で照らし合わせ、合わなければエラー。`const: null` はどの `T` でもよい(結果が省略可能になる。`void` なら結果は `void` のまま)。
5. **結果が省略可能になるとき。** 結果が型 `T`(`void` でない)で、次のどれかなら結果は `T?` になる。当てはまらない枝がある(§3.5.2)、`const: null` の `then` がある、どれかの `then` が `T?`。
6. **根の match。** 根が match なら、Composite の `output_schema` は 4・5 で決めた結果の型。省略可能なら、Composite が null を返した周期は、外側の接続から見て値なしになる(conditional-dataflow.md §4.1・§4.8)。

## 4. 引数を公開する規則

Composite の `arguments`(公開する引数の一覧)は、次の規則で作る。

1. **元の名前のまま公開する。** `args` に書かなかった引数と、`expose` に元の名前を書いた引数は、子の引数名がそのまま公開名になる。
2. **`expose` で名前を変えられる。** `{ expose: path }` は、子の引数を `path` という名前で公開する。公開名は `validate_name` の規則に従う。
3. **同じ公開名を複数の子に渡してよい。** 1 つの公開引数の値を、その名前を持つすべての子の引数に渡す。ただし、それらの子の引数の型(`ArgumentType`)が全部同じでなければエラーにする(型付きの引数は型の識別子も、§3.4)。
4. **衝突はエラーにする。** 元の名前のまま公開した結果、別々の子の同名の引数が同じ公開名になり、規則 3 の型の条件を満たさない場合はエラーにする。エラーメッセージには衝突した両方のノードの位置(§6)を書き、`expose` で名前を付けるよう案内する。型が同じなら規則 3 として共有になる。
   - 意図しない共有を避けたいときは `expose` で別の名前を付ける。
5. **型・既定値・説明は子から引き継ぐ。** 公開引数の `type_name` は子の引数の型。`default` と `description` は、`expose` のオブジェクト形で指定があればそれを、なければ**最初に出てきた子**の引数のものを使う。指定した `default` は型と照合し、合わなければエラー。
6. **公開する引数の並び**は、式の木を §5 の評価順(根の引数の宣言順、深さ優先)にたどって、**公開名が最初に出てきた順**とする。
7. ContainerProcess の子の Container(第 1 引数に相当するもの)は引数ではなく、スロットから渡す。公開しない。
8. **`match` の中も同じ規則でまとめる。** `on` と、すべての `case` の `then`・`default` の中の `expose` と書かなかった引数を、1〜5 の規則のまま Composite の引数にまとめる。Composite の manifest は枝に関係なく 1 つなので、通らない枝でしか使わない引数も、既定値がなければ必須のままになる。枝でしか使わない引数を任意にしたいときは `expose` の `default` を書く。
   - 規則 6 の並びでは、match は `on`、`cases` の配列の順、`default` の順にたどる。
   - `ref` は公開しない。

## 5. 評価

### 5.1 評価順

Composite を `call` すると、根のノードを次の手順で評価する。

```text
eval(node):
    for arg in 子の manifest の arguments の宣言順:
        process なら  値 = eval(子のノード)
        match なら    値 = eval_match(match)
        const なら    値 = 定数
        expose なら   値 = Composite の引数(公開名)の値
        ref なら      値 = 名前の値(§3.5.3)
    子の manifest で引数を検査する(check_manifest_before_call 相当)
    子の本体関数を呼ぶ(ContainerProcess ならスロットの Container を渡す)
    → 戻り値

eval_match(match):
    v = eval(on のノード)                       # 1 回だけ
    枝を決める: v が null なら null の枝、鍵 1 つのオブジェクト {"<完全名>": 中身} ならその完全名の枝
    その枝の case があれば   as があれば 名前 = 中身。then を評価する(下の eval_expr)
    なければ default があれば default を評価する
    どちらもなければ         → null
    → 結果

eval_expr(e):  process なら eval(e)、match なら eval_match(e)、const なら定数、ref なら名前の値
```

- match は、**選んだ枝の式だけを評価する**。選ばなかった `then`・`default` の子は呼ばない(副作用もない)。
- `on` の値が null でも包んだオブジェクトでもない、または `on` の union に無い完全名で包まれているときは、その match の位置(§6)の `JuizError::CompositeNodeError` にする(`child_type_name` は `match`)。接続の `case` は警告で済ませる(conditional-dataflow.md §10.2)が、Composite は 1 回の `call` の中なので、型と違う値は呼び手にエラーとして返す。鍵の比較は完全名の文字列の一致だけ(conditional-dataflow.md §10.2 と同じ)。
- Composite の中では値なしの規則を使わない(conditional-dataflow.md §4.8)。`on` の子の null は null の枝として扱い、match の結果の null もそのまま親の引数に渡る。

- 順番は**子の manifest の `arguments` の宣言順**で、**深さ優先**(引数を全部評価してから、その子を呼ぶ)である。conf の `args` に書いた順番ではない(conf のオブジェクトはキーの順番を保たないため)。
- ContainerProcess は冪等とは限らないので、この評価順は仕様として固定し、変えるときは互換性のない変更として扱う。
- どこかのノードでエラーが起きたら、そこで評価をやめてエラーを返す。それより後のノードは呼ばない。**それまでに呼んだノードの副作用は取り消さない。**

### 5.2 Composite の入口

- Composite 自体の `call` は、今の `ProcessImpl::call` と同じく、公開引数の一覧で `check_manifest_before_call` をしてから合成した本体を呼ぶ。
- `invoke` / `execute` / 接続 / p_apply / Topic の `subscribes` は、公開引数(inlets)に対して今のまま働く。

### 5.3 memo

- memo は **Composite 単位**。Composite のインスタンスの `use_memo` が今の Process と同じ意味で働く(outlet に 1 つ)。
  - 今の Process はインスタンスの `use_memo` を Factory の値で上書きするが、Composite の Factory は `use_memo` を持たないので、**インスタンスの manifest の `use_memo` をそのまま使う**(省略時は `false`)。
- 中間値(根以外のノードの戻り値)は memo しない。子の Factory の `use_memo` の設定は使わない。
- そのため、入力の一部だけ変わっても全ノードを計算し直す。

### 5.4 中間値のトレース

- Composite のインスタンスの manifest に `trace: true`(既定は `false`、`ProcessManifest::trace`)を書くと、各ノードを評価するたびに、ノードの位置(§6)と戻り値の要約をログ(`log::info`)に出す。
- match では、枝を決めたときに、match の位置と選んだ枝(`case` の完全名、`null`、`default`、当てはまらない)をログに出す。match の結果も、ノードと同じく位置と値の要約を出す。
- 中間値を profile や API から読めるようにはしない。

## 6. エラーの位置情報

子でエラーが起きたとき、Composite は「式の木の中のどのノードで失敗したか」を付けて返す。

- **位置の書き方**: 根を `body` とし、子の引数名を `.` でつないだ道筋。例: `body.img.img` は、根の `img` 引数に入るノードの、さらに `img` 引数に入るノード。
- **match の位置**: match そのものの位置を `P` として、`on` のノードは `P.on`、`case` の `then` は `P[<完全名>]`(`case: null` は `P[null]`)、`default` は `P[default]`。その下は今のとおり `.<引数名>` でつなぐ。
  - 例: §3.5 の例で `relocalize` の `r` 引数は `body[examples.navigation.Relocalize].r`、`decide_action` は `body.on`。引数 `pose` に入る match の中なら `body.pose[examples.navigation.Hold]`。
  - 定義時のエラーで `case` の要素そのものを指すとき(同じ枝を 2 回書いた、など)も `P[<完全名>]` を使う。`as` の名前のエラーも同じ。
- エラーには少なくとも、Composite の `type_name`、ノードの位置、そのノードの子の `type_name`、元のエラーを含める。
  - 例: `Composite(capture_gray_save) failed at body.img.img (video_capture_readandget): <元のエラー>`
- 新しいエラーの種類 `JuizError::CompositeNodeError { type_name, path, child_type_name, error }` を足す(C2)。元のエラーは `anyhow` の context として残す。
  - `error` は元のエラーの一番外側のメッセージ。元のエラー自体は context の下にあり、`root_cause()` などで取り出せる。
  - 入れ子の Composite の中で失敗したときは、外側と内側の両方の位置が付く。例: `Composite(outer) failed at body.arg1 (inner): Composite(inner) failed at body.arg1 (fail_if_negative): <元のエラー>`
  - 子を呼ぶ前の引数の検査(`check_manifest_before_call`)で失敗したときも、そのノードの位置を付ける。
- 定義時のエラー(§3、§4 の規則違反)も同じ位置の書き方で、どのノードの何が悪いかを示す。種類は `JuizError::CompositeManifestInvalidError { type_name, path, message }`(C1 で追加)。`path` は規則違反が見つかったノードの位置で、定義全体の規則(使っていないスロットなど)では空にする。

## 7. CompositeContainer(conf の `composite_containers:`)

### 7.1 インスタンスの作り方

```yaml
containers:
  - { type_name: video_capture, name: cv_camera0 }
  - { type_name: filesystem, name: filesystem0 }
composite_containers:
  - name: cam_fs0
    namespace: robot1                    # 任意。今の Container と同じ規則
    slots:
      camera: cv_camera0                 # 名前(CompositeContainer のネームスペースで解決)
      fs: "core://core/container/filesystem0::filesystem"   # ID でもよい
    processes:
      - { type_name: capture_gray_save, name: cgs0 }
processes:
  - { type_name: some_pure_composite, name: c0 }   # Container を含まない Composite は普通の Process と同じ場所に書く
```

- `composite_containers:` の各要素は `name`(必須)、`namespace`(任意)、`slots`(必須)、`processes`(任意)を持つ。
- `slots` の値は、Container の名前(文字列)、ID 文字列(`://` を含む)、`{ name, namespace }` のどれか。名前のネームスペースは、ネームスペース仕様の規則(相対名は CompositeContainer のネームスペースから、先頭 `/` は絶対)で解決する。`{ name, namespace }` は `namespace` と `name` をつないだ名前と同じ(`{ name: c1, namespace: /robot2 }` は `/robot2/c1`、`{ name: c1, namespace: arm }` は CompositeContainer のネームスペースの下の `arm/c1`)。
- 参照先はこの juiz プロセスの Container でなければならない(副系の Container は使えない)。見つからなければエラー。
- `processes` に書いた CompositeContainerProcess を作るとき、その Composite が宣言したスロットがすべて `slots` にあり、参照先の Container の `type_name` が宣言と一致しなければエラーにする。`slots` に余分なスロットがあってもよい(1 つの CompositeContainer に、異なるスロットを使う複数の Composite を載せられる)。
- CompositeContainerProcess は、今の ContainerProcess と同じく CompositeContainer のネームスペースに置く(issue #149 と同じ)。`processes` の各要素には、今の ContainerProcess と同じく `p_apply`、`publishes`、`subscribes` を書ける。
- スロットを持つ Composite(ContainerProcessFactory)を `processes:` に書いたらエラーにする(`composite_containers:` の `processes` に書く)。
- 名前で参照したとき、同じネームスペースに同じ名前で型の違う Container が複数あれば、どれか決められないのでエラーにする(ID で書けば区別できる)。
- CompositeContainer をスロットの参照先にすることはできない(エラー)。
- CompositeContainer は Container の Factory を持たない(`container_factories` に `composite_container` は現れない)。コードからは `CoreWorker::create_composite_container`、conf からは `composite_containers:`(C4)で作る。

### 7.2 実体

- CompositeContainer は `ContainerImpl<CompositeSlots>` で、`CompositeSlots` はスロット名 → `ContainerPtr` の対応表。参照先の Container は `Arc`(`ContainerPtr`)で持つ。
- CompositeContainer の `type_name` は固定の `composite_container` とする。

### 7.3 ロック

- CompositeContainerProcess の本体は、CompositeContainer をロックしてスロットの `ContainerPtr` を**複製したら、すぐにロックを放す**。そのあと §5 の順に子を呼ぶ。
- 各子は自分の Container を自分でロックする(今の `bind_container_function` のまま)。
- 同じ Container を複数のスロットや複数のノードで使ってよい。子を順に呼ぶので、デッドロックしない。
- **Composite 全体での排他はしない。** 子の呼び出しの合間に、他の Process が同じ Container を触ることがありうる。

### 7.4 寿命

- CompositeContainer のスロットが参照している Container は、**削除を拒否する**。`container_destroy` はエラー(新しい種類 `JuizError::ContainerInUseError`、参照している CompositeContainer の ID を含める)を返す。先に CompositeContainer を消せば消せる。
- CompositeContainer を削除すると、今の Container と同じく、その CompositeContainerProcess を削除し、スロットの参照を放す。参照先の Container は消さない。
- 子の Factory を外す(プラグインを外す)機能は今はないので、Composite が子の本体関数を持ち続けることは問題にならない。外す機能を作るときに扱いを決める。
- Composite は子の本体関数と一緒に子の Factory も持ち、本体関数より後に放す。本体関数はプラグインのライブラリの中にあるので、System の後始末で Factory が先に消えてライブラリが閉じられても、Composite が持つ本体関数が残らないようにするため(C4 で、conf の読み込みの途中で失敗したときに落ちることが分かった)。

## 8. ID と profile

### 8.1 ID

ID の形式は変えない。種類(class)も新設しない。

| もの | ID |
|---|---|
| Composite Process | `<broker_type>://<broker_name>/process/[<ns>/]<name>::<type_name>` |
| CompositeContainerProcess | `<broker_type>://<broker_name>/container_process/[<ns>/]<name>::<type_name>:<CompositeContainer の名前>` |
| CompositeContainer | `<broker_type>://<broker_name>/container/[<ns>/]<name>::composite_container` |

### 8.2 manifest と profile

Composite の manifest(`ProcessManifest`)と profile(`ProcessProfile`)は、今の項目を次のように埋める。

| 項目 | 値 |
|---|---|
| `arguments` | §4 で作った公開引数の一覧 |
| `outputs` | 根の子の `outputs`。根が match なら付けない(古い書き方で、型は `output_schema` で表す) |
| `output_schema` | 根の子の `output_schema`。根が match なら §3.5.4 の結果の型 |
| `language` | 子(入れ子の Composite は、その子まで含む。match はすべての枝の子を含む)の `language` がすべて同じならその値、混ざっていれば `mixed` |
| `factory` | Composite Process は `composite_process_factory`、CompositeContainerProcess は `composite_container_process_factory` |
| `container_type` | CompositeContainerProcess では `composite_container` |
| `publishes` / `subscribes` | インスタンスの manifest に書いたもの。子の Topic の設定は使わない |

新しい任意の項目 `composition` を足す。古いクライアントは知らない項目を無視すればよい(serde の既定値で `None`)。

```yaml
composition:
  containers:                     # スロット名 → Container の type_name(宣言がなければ空)
    camera: video_capture
    fs: filesystem
  body:                           # 正規化した式の木
    process: filesystem_imwrite
    container: fs
    args:
      img:
        process: cv_cvt_color
        args:
          img: { process: video_capture_readandget, container: camera, args: {} }
          code: { const: "BGR2GRAY" }
      filename: { expose: path }
```

- `body` は**正規化した形**で出す。書かなかった引数も `{ expose: <公開名> }` として現れ、すべてのノードに `args` がある。
- match は書いたとおりの形(`{ match: { on, cases, default } }`)で出し、`on`・`then`・`default` の中のノードも同じく正規化する。`cases` は書いた順のまま。書かなかった `as`・`default` は出さず、書かなかった枝を補うこともしない。`ref` は `{ ref: <名前> }`。

  ```yaml
  body:
    match:
      on: { process: decide_action, args: {} }
      cases:
        - case: examples.navigation.Relocalize
          as: r
          then: { process: relocalize, args: { r: { ref: r } } }
        - case: examples.navigation.Hold
          then: { const: null }
  ```
- Composite の Factory の profile(型の情報)にも同じ `composition` を出す。
- CompositeContainer の profile(`ContainerProfile`)には、スロット名 → 参照先の Container の ID を `slots` として出す。

`composition` と `slots` は HTTP・qmp のどちらの API でも `*/profile`(古い名前 `*/profile_full`、manifest-profile.md §7)に含まれる(`system/profile?recursive=true` の `core_store` にも出る)。

### 8.3 表示(C5)

- **CLI**: `juiz process list --long` と `juiz container-process list --long` は、Composite の行の下に式の木を字下げして出す。`juiz container list --long` は、CompositeContainer の行の下にスロットと参照先の Container の ID を出す。`info` も profile の後に同じ内容を出す。`--long` を付けないときの出力(ID の配列)は変えない。

  ```text
  NAMESPACE  NAME    TYPE           ID
  /          chain0  add_chain:cc0  http://127.0.0.1:8000/container_process/chain0::add_chain:cc0
      example_container_increment [b: example_container]
      └─ arg1: example_container_increment [a: example_container]
         └─ arg1 = $arg1
  ```

  木の 1 行は 1 つの引数で、子の式は `<引数名>: <子の型>`、定数は `<引数名> = <値>`、公開した引数は `<引数名> = $<公開名>`。スロットを使うノードには `[<スロット名>: <Container の型>]` を付ける。根の行には引数名がない。

  match は `match` の行(引数に入るなら `<引数名>: match`)の下に、`on:`、`case`、`default` の行を書いた順に並べる。`case` の行は `case <名前空間を除いた名前>`(`null` はそのまま)に、`as` があれば ` as <名前>` を付け、`then` が子の式なら `: <子の型>`、定数なら ` = <値>`、`ref` なら ` = &<名前>`、入れ子の match なら `: match` を続ける。`default` も同じく `default: <子の型>` / `default = <値>`。`ref` の引数は `<引数名> = &<名前>`。

  ```text
  NAMESPACE  NAME  TYPE               ID
  /          pr0   patrol_relocalize  http://127.0.0.1:8000/process/pr0::patrol_relocalize
      match
      ├─ on: decide_action
      ├─ case Relocalize as r: relocalize
      │  └─ r = &r
      └─ case Hold = null
  ```
- **管理画面**: Process / ContainerProcess の性質欄に「合成(Composition)」の欄を足し、式の木を入れ子のリストで出す。match も CLI と同じ構造(`on`・`case`・`default` の行の下に式)の入れ子のリストで出し、`case` の完全名は説明(ツールチップ)に出す。CompositeContainerProcess では、スロットから参照先の Container へ移れる。CompositeContainer の性質欄には「差込口(Slot)」の欄でスロットと参照先の Container を出し、参照される側の Container には、どの CompositeContainer のどのスロットから参照されているかを出す(削除を拒否される理由が分かるように、§7.4)。
- 表示のために API は足していない。どちらも §8.2 の profile を読むだけ。

### 8.4 実行時の定義(C7)

実行中の juiz に、ブローカー API で Composite の Factory と CompositeContainer を足したり消したりできる。定義の形は conf と同じ(`composites:` の 1 件、`composite_containers:` の 1 件)。

| API(HTTP のパス。qmp も同じクラス名・関数名) | 引数 | 戻り値 |
|---|---|---|
| `POST /api/composite/create` | ボディ `{"__manifest__": <Composite の定義>}` | Factory の manifest(§8.2、`composition` を含む) |
| `GET /api/composite/list` | なし | Composite の型名の配列(名前順) |
| `GET /api/composite/profile?identifier=<型名>` | 型名 | Factory の profile。Factory は実行時の状態を持たないので Factory の manifest と同じ(manifest-profile.md §5) |
| `DELETE /api/composite/destroy?identifier=<型名>` | 型名 | 消した Factory の manifest |
| `POST /api/composite_container/create` | ボディ `{"__manifest__": <composite_containers: の 1 件>}` | CompositeContainer の profile(`identifier` と `slots` つき) |

- Rust の `BrokerProxy` には `CompositeBrokerProxy` トレイト(`composite_create` / `composite_list` / `composite_profile`(古い名前 `composite_profile_full` は `#[deprecated]` の別名、manifest-profile.md §8.4) / `composite_destroy` / `composite_container_create`)を足した。HTTP・qmp・メッセンジャー系の BrokerProxy と CoreBroker が実装する。
- **作成**: スロット(`containers`)が無ければ Process の型、あれば CompositeContainerProcess の型として登録する(conf と同じ、§3.3)。子はその juiz プロセスに登録済みの Factory(先に足した Composite を含む)から探す。定義の誤りは conf と同じエラー(`CompositeManifestInvalidError`。子の Factory が見つからない、子に無い引数名、公開引数の衝突など)、同じ型名の Factory があれば `FactoryOfSameTypeNameAlreadyExistsError` で、どちらも何も登録しない。
- 作った Composite は普通の型として、`process/create`(スロットがあれば CompositeContainer に `container_process/create`)でインスタンスを作れる。
- **CompositeContainer**: `name`・`namespace`・`slots`・`processes` は §7.1 と同じ。ただし `namespace` は**絶対**として扱う(先頭の `/` はあってもなくてもよい。conf のように System の既定ネームスペースからは解決しない)。スロットの名前は CompositeContainer のネームスペースから解決する。`processes` の作成に失敗したら、作った CompositeContainer は消してからエラーを返す。CompositeContainer の削除と一覧は Container と同じ `container/destroy` / `container/list`。
- **削除**: 消せるのは Composite の Factory だけで、プラグインの Factory は `NotCompositeError`。その型のインスタンス(Process / ContainerProcess)があるか、他の Composite が子として使っていれば `CompositeInUseError`(使っているものの ID と `Composite(<型名>)` を並べる)で、先にそちらを消す。
- **範囲**: Composite の Factory はその juiz プロセスだけのもので、`list` はサブシステムをたどらない。
- **CLI**: `juiz composite create <ファイル>` は YAML / JSON のファイルを読み、Composite 1 件(`type_name` と `body`)か、`composites:` / `composite_containers:` を持つもの(conf の一部)を、`composites` を配列の順に登録してから CompositeContainer を作る。`juiz composite list [--long]`(`--long` は種類と式の木)、`juiz composite info <型名>`、`juiz composite destroy <型名>`。CompositeContainer は `juiz container destroy <ID>` で消す。どれも `-s` のサーバーに対して動く。

  ```text
  $ juiz composite create def.yaml
  created: inc_twice (process)
    increment_process
    └─ arg1: increment_process
       └─ arg1 = $x
  created: core://core/container/cc0::composite_container
    c -> core://core/container/ca::example_container
  ```
- **pyjuiz**: `SystemProxy` の `create_composite(dict)` / `composites()` / `composite(type_name)` / `destroy_composite(type_name)` / `create_composite_container(dict)`(ContainerProxy を返す)/ `destroy_container(id)`。サーバーのエラーメッセージは例外の引数に入る。

## 9. 言語の規則

- 汎用経路(§5)は子の間を `Capsule` で渡すので、同じ juiz プロセスの中なら、**言語の違う子を混ぜてよい**。この場合 `language` は `mixed` になる。
- 段の間のシリアライズの省略は、遅延評価(#3、L0〜L3、[lazy-evaluation.md](lazy-evaluation.md))で、同じ言語・同じ ABI の子の間だけで効く。Composite 側では何もしない。

## 10. 接続(Connection)との使い分け

| | Composition | 接続(Connection) |
|---|---|---|
| 結合の時期 | 定義時(Factory を作るとき) | 実行時(インスタンス同士) |
| 単位 | 1 つの Process(1 回の call、1 つの memo) | ノードごとに Process、memo、ロック |
| 中間結果 | 見えない(`trace` でログに出す) | 各ノードの出力として見える・他から読める |
| つなぎ替え | 定義し直し | 実行中にいつでも |
| 範囲 | 同じ juiz プロセス内 | ブローカー越し・別プロセス・別言語 |
| 分岐 | 木だけ。`match` で枝ごとに次の式を選べる(§3.5) | 1 つの出力を何本にでも配れる(Topic もある)。`case` で枝ごとに流し先を選べる(conditional-dataflow.md §10) |
| 部分的な memo | 効かない(毎回全ノードを計算) | 変わっていない段は memo が効く |
| 再利用 | 型として何度でもインスタンス化できる | 構成は conf ごと |

Composition が向くもの:

- 画像処理のパイプラインなど、外から 1 回の呼び出しで済ませたい処理の組
- 「センサを読む → 制御則 → モータに出す」を 1 つの EC に bind して、段の順番を保証したいとき
- 既存の Process の前後に単位変換やアダプタを付けたいとき(どちらの Process も直さない)
- 内部の引数を `const` で隠し、外に出す引数を絞りたいとき

接続が向くもの:

- 中間結果を複数の相手に配りたい、他から読みたい
- 別プロセス・別マシン・副系の Process をつなぎたい
- 実行中につなぎ替えたい
- 重い段の memo を効かせたい

## 11. 互換性

- 変えないもの: `Process` トレイト、`ProcessImpl`、接続の仕組み、通信形式、ID の形式、既存の C ABI 関数、既存の conf のキー。
- 足すもの: conf の `composites:` / `composite_containers:`、`ProcessManifest` / `ProcessProfile` の任意の項目 `composition`、`ProcessManifest` の任意の項目 `trace`、`ContainerProfile` の `slots`、`ProcessFactory::body()`(子の本体関数を取り出す)と `ProcessFactory::manifest()`(子の型の情報を取り出す)、`ContainerProcessFactory` の同名のメソッド、エラーの種類 `CompositeManifestInvalidError` / `CompositeNodeError` / `ContainerInUseError` / `CompositeInUseError` / `NotCompositeError`、ブローカー API の `composite` / `composite_container` クラス(C7)。
- `ProcessFactory` トレイトに必須のメソッドが 2 つ増えるので、juiz_core の外で `ProcessFactory` を実装しているコードは対応が要る(juiz の中の実装 `ProcessFactoryImpl` / `ProcessFactoryWrapper` は対応済み。Python / C++ / Haskell のプラグインの Factory はすべて `ProcessFactoryImpl` で作るので、そのまま子に使える)。
- `BrokerProxy` トレイトの親に `CompositeBrokerProxy` が増える(C7)。juiz_core の外で `BrokerProxy` を実装しているコードは対応が要る(juiz の中の BrokerProxy は対応済み)。
- 同じく `ContainerProcessFactory` トレイトにも必須の `manifest()` と `body()`(Container を受け取る本体関数 `Fn(ContainerPtr, CapsuleMap)`)が増える(C3)。juiz の中の実装 `ContainerProcessFactoryImpl` / `ContainerProcessFactoryWrapper` は対応済みで、各言語のプラグインの ContainerProcess はそのまま子に使える。

- **match(§3.5、Step 6)で変わるもの**:
  - conf の `composites:` と API の `composite/create` の定義の形は足すだけ(`match`・`ref`)。match を含まない Composite の定義・manifest・profile は今のまま。
  - juiz_sdk の `CompositeNode` / `CompositeArgument` は公開の型なので、`CompositeArgument` に match と `ref` の形を足し、`CompositeManifest::body` / `Composition::body` を「ノードか match」の型にする変更は、juiz_sdk の**破壊的な変更**になる(0.x の版上げで出す)。
    - Step 6.1 で決めた型の名前: 根は `CompositeRoot::{Node(CompositeNode), Match(CompositeMatch)}`(`From<CompositeNode>` があるので `CompositeManifest::new(type_name, node)` はそのまま書ける。中のノードは `as_node()`)、match は `CompositeMatch { on, cases, default }` と `CompositeCase { case, as_name, then }`、引数の値は `CompositeArgument::Match(Box<CompositeMatch>)` と `CompositeArgument::Ref(String)`。`then`・`default` も `CompositeArgument` で表し、`Expose` は読み込みと定義時の検査で拒む。
    - 型の検査と結果の型(§3.5.4)は `CompositeTyping`(`on_union`・`case_scope`・`match_schema`)にまとめ、juiz_sdk の `build_process_manifest` と juiz_core の型検査(§3.4 の 5)の両方から使う。木の中の子の型名の一覧は `CompositeRoot::child_processes()`(match はすべての枝)。
  - 古い CLI・管理画面・pyjuiz は、match を含む Composite の profile の `composition.body` を読めない(式の木を表示できない)。Composite の呼び出し・接続は今のまま使える(公開引数と `output_schema` は今の形のため)。match を使う System の最低版(Step 6.3 で出す版、0.8.0)を公式サイトのガイドに書き、それ以上の手当てはしない。
  - 子の Factory に新しいメソッドは要らない。

## 12. Step との対応

| Step | issue | この文書の範囲 |
|---|---|---|
| C1 SDK | #166 | §3.2 の式の木の型(`CompositeManifest`)、§4 の公開引数を作る関数と衝突検出、§8.2 の `composition`。juiz_sdk の `manifests::composite_manifest`(`CompositeManifest::build_process_manifest`) |
| C2 core(Container なし) | #167 | `ProcessFactory::body()` / `manifest()`、§5 の評価、§6 のエラー、§3.2 の入れ子と循環の検出。juiz_core の `CompositeProcessFactory`、`composite_process_factory_create`、`CoreWorker::register_composite`(conf を使わずにコードから登録する入口)。スロットを持つ Composite はエラーにする(C3 まで) |
| C3 core(Container あり) | #168 | §7 の CompositeContainer、ロック、寿命。`ContainerProcessFactory::body()` / `manifest()`、juiz_core の `CompositeContainerProcessFactory`、`composite_container_process_factory_create`、`CoreWorker::register_composite_container`(スロットを持つ Composite の登録)と `CoreWorker::create_composite_container`(CompositeContainer を作る入口)。conf を使わずにコードから作る |
| C4 conf とベンチマーク | #169 | §3.1 / §3.3 / §7.1 の conf の読み込み、ネームスペース、ベンチマーク。juiz_core の system_builder(`composites.rs`)。ベンチマークは `juiz_core/tests/integration/bench/composite.rs`(`#[ignore]`、結果は #169 に残す) |
| C5 表示 | #170 | §8.2 の `composition` と `slots` が HTTP / qmp で読めること、§8.3 の CLI と管理画面の表示。§5.4 の trace のログの確認。テストは `juiz_core/tests/integration/composition/display.rs` と `brokers/qmp_broker/tests/qmp_composite_test.rs` |
| C7 実行時の定義 | #171 | §8.4 のブローカー API(`composite` / `composite_container`)、`CompositeBrokerProxy`、CLI の `juiz composite`、pyjuiz。テストは `juiz_core/tests/integration/composition/api.rs` と `brokers/qmp_broker/tests/qmp_composite_api_test.rs` |
| C8 型検査 | #172 | §3.4。ノードの戻り値の型と親の引数の型の定義時検査(#163 Step 4 の `check_connectable`)。juiz_core の `CompositeBody::build`(`check_types`)と juiz_sdk の `build_process_manifest`(`const`・`default`・公開名) |
| 6.0 match の仕様書 | #719 | この文書の §3.5 と、§3.2・§3.4・§4・§5・§6・§8・§10・§11 の match の項。conditional-dataflow.md §4.8・§10.6 |
| 6.1 match の SDK と core | #720 | §3.5 の定義の型・読み書き・正規化・公開引数(§4 の 8)・`const` の検査(juiz_sdk)、型の検査・結果の型・評価・エラーの位置・trace(juiz_core)。conf と `composite/create` はそのまま通る。テストは枝 × 当てはまる / 当てはまらない / null / `default`、入れ子、`ref`、型のエラー、外側の接続で値なしになること |
| 6.2 match の表示 | #721 | §8.3 の CLI の木(`process list --long`・`composite list --long`・`info`)、管理画面の「合成」の欄、`api/types.ts`、pyjuiz で読めること |
| 6.3 match のサンプルとサイト | #722 | §3.5 の例を Rust と Python のサンプルに、公式サイトのガイド節、最低版(§11)。リリースはここ |

## 13. 対象外(後の Step か、未定)

- DAG(同じ部分式を 1 回だけ評価して複数の引数に配る)。match の `on` を `ref` で配ること(§3.5.3)だけは扱う
- match で `ref` からフィールドを取り出すこと(`ref: r.hint`)
- match の `then`・`default` に `expose` を書くこと、`on` に `const`・`expose`・`ref`・`match` を書くこと
- レコードの union 以外(`T?`・列挙・基本型)の値での分岐
- 枝ごとに違う型を返して、match の結果を union にまとめること
- CompositeContainerProcess の型を子に使う入れ子(スロットの受け渡し)
- Composite 全体での Container の排他
- 言語側での定義(pyjuiz の `compose(...)` など)。実行時の定義(C7)は §8.4
- 接続済みのインスタンス群から Composite を作る機能(`from-connections`)
- 式の文字列表記(`filesystem_imwrite(fs, img=cv_cvt_color(...), filename=$path)`)
- Composite から IDL の `process` 宣言を書き出す機能(#163 関連)
- 段の間のシリアライズの省略(遅延評価、#3 の L0〜L3)
