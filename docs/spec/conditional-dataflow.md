# 条件付きデータフロー仕様

- 状態: 確定(条件付きデータフロー Step 0、issue #644、2026-11-29)。§4・§6 の `last_output_none`・§8 の Rust と Python は Step 2(#646)で、§5 と §6 の `run_on` の表示は Step 3(#647)で、§8 の C++・Haskell・Zig と §9 のサンプルは Step 4(#648)で実装した。§10 の接続の `case` は Step 5.0(#699、2026-11-30)で足した。Composite の `match`(§10.6・composition.md §3.5)は Step 6.0(#719、2026-12-01)で足した
- 親 issue: #643。計画と経緯はプロジェクトの計画書 conditional-dataflow-plan.md(2026-11-27 確定)にある
- 関連: [datatype.md](datatype.md) §3.1・§7.2・§8・§11(`T?` と型の互換性)、[manifest-profile.md](manifest-profile.md)(Process の manifest と profile)、[composition.md](composition.md)、[broker-plugin-abi.md](broker-plugin-abi.md)
- この文書は Step 1〜4(#645〜#648)と Step 5(union と `case`、#649。5.0〜5.4 = #699〜#703、計画はプロジェクトの計画書 union-case-plan.md、2026-11-30 確定)の実装の基準になる。実装で仕様を変えるときは、同じ PR でこの文書を直す。Step 6(Composite の `match`、#650。6.0〜6.3 = #719〜#722、計画はプロジェクトの計画書 composite-match-plan.md、2026-12-01 確定)の規則は composition.md §3.5 に書いた
- 「しなければならない」「エラーにする」は必須の規則、「してよい」は任意を表す

## 1. 目的と範囲

「条件が成り立った周期だけ、下流の Process を動かす」ことを、Process の冪等性を崩さずに書けるようにする。

代表例: 移動距離を積算し、一定距離ごとに衛星やカメラで自己位置を更新する(§9)。

```text
odometry_integrator(container: 積算距離, twist) -> Pose?   // 閾値を超えた周期だけ hint を返し、他は null
   --apply--> relocalize(hint: Pose) -> Pose              // 自分の EC で、新しい hint が来た周期だけ動く
   --apply--> odometry_integrator の inlet(結果で位置を直し、積算を 0 に戻す)
```

足すものは 3 つ。

| 仕組み | 内容 | 節 | Step |
|---|---|---|---|
| apply 接続 | 上流の出力を下流の inlet のバッファに入れ、updated を立てるだけ。下流は実行しない(`p_apply` の接続版) | §3 | 1(#645) |
| 値なし | 戻り値を `T?` と宣言した Process の `null` を「値なし」として扱い、push・apply は送らず、pull は下流を短絡する | §4 | 2(#646) |
| `run_on: updated` | 新しい値が届いた周期だけ、EC からの execute で本体を動かす | §5 | 3(#647) |
| 接続の `case` | 戻り値がレコードの union のとき、枝が合う接続にだけ中身を流す | §10 | 5(#649) |
| Composite の `match` | Composite の式の中で、レコードの union の枝ごとに次に評価する式を選ぶ | composition.md §3.5 | 6(#650) |

方針(計画書 §3 で合意したこと):

1. **Process の参照を Process に渡す形にはしない。** Process は「何をすべきか」を戻り値で表し、実際に下流を動かすのは juiz の側(接続)にする。パターンマッチの考え方で、冪等性と memo を保つ。
2. 新しい仕組みは、使わなければ今の動きを変えない。今ある conf・Process・接続は、このまま同じに動かなければならない(例外は §7.1 の「知らない接続の型」だけ)。

## 2. 用語

| 用語 | 意味 |
|---|---|
| push / pull / apply | 接続の型(`ConnectionType`)。push は上流の execute の後に下流を同期実行する(今のまま)。pull は下流の invoke のときに上流を invoke する(今のまま)。apply は §3 |
| 省略可能な戻り値 | `output_schema` の `avro` が `["null", T]` か `[T, "null"]` の union である戻り値(datatype.md §3.1 の `T?`)。JIDL では `T?`。`null` を含むレコードの union(datatype.md §3.5 の省略可能な union)も含む(Step 5) |
| 省略可能な引数 | 引数の `schema` の `avro` が上と同じ union である引数。型なしの引数(`schema` を持たない)は省略可能**でない**とみなす |
| null | `Capsule::Value(Value::Null)` か `Capsule::Empty`。どちらも同じに扱う |
| 値なし | §4.1 の条件で作られる「今回は出力がない」という結果。中身は null に**値なしの印**(§4.6)を付けたもの |
| 短絡 | pull で集めた引数に値なしがあり、それを受け取れないとき、本体関数を呼ばずに自分の結果も値なしにすること(§4.3) |
| inlet の updated フラグ | 今の `Inlet::updated`。`p_apply` と apply(§3)で立ち、`collect_value` で下りる。push(`Inlet::store`)では立たない(今のまま) |
| updated(Process) | 今の `Process::is_updated()`。memo が空、inlet の updated フラグ、上流の `is_updated` のどれかで真になる。memo を使うかどうかの判定に使う |
| 新しい入力がある | §5.2 の定義。`run_on: updated` の判定に使う。updated(Process)とは「memo が空」を数えない点が違う |

## 3. apply 接続(Step 1)

### 3.1 意味

- `ConnectionType::Apply` を足す(juiz_sdk)。文字列は `Apply`(`ConnectionProfile` などに出す形)。読むときは `apply` / `Apply` / `APPLY` を受け付ける(今の push・pull と同じ)。
- 上流が execute したら(EC の周期でも、上流が push で動かされたときでも)、その出力を下流の、接続で指定した引数の inlet のバッファに入れ、その inlet の updated フラグを立てる。`p_apply` と同じ結果になる。
- **下流は実行しない。** 下流は自分の EC の周期(または pull されたとき)に、バッファの値を使って動く。重い下流で上流の EC を止めないため。
- 上流の `invoke`(下流から pull されたとき)と `call` / `call_partial` では apply しない。push と同じく、execute(と push_by)の後だけ送る。
- バッファは 1 つなので、下流が動く前に上流が 2 回 apply したら、後の値だけが残る(キューにはしない)。
- 下流の inlet が pull 接続も持っているときは、今の `collect_value` のとおり pull の結果がバッファを上書きする。apply と pull を同じ引数に混ぜることは勧めない(エラーにはしない)。
- apply で立てた updated フラグは、`is_updated` の連鎖で pull の下流からも見える(計画書 §5 の 2)。下流の memo も正しく無効になる。
- 逆に、apply の**上流**の `is_updated` は、下流の inlet の `is_updated` に数えない(Step 1 の実装で決めた)。上流から届いた値は updated フラグで表すので足りる。数えると、上流が一度も動いていない間は下流の memo が使えず、apply の輪(§9)では `is_updated` の問い合わせが輪を回り続けて止まらないため。

### 3.2 ロック

apply は下流の **読み出しロック** で行わなければならない。

- 理由: §9 の例のように apply は輪になる(A →apply→ B →apply→ A)。A の execute は A の読み出しロックを持ったまま B に apply し、同時に B の execute は B の読み出しロックを持ったまま A に apply する。今の `Process::p_apply` は `&mut self` で書き込みロックを取るので、これを使うと互いに待ち合って止まる。自分自身への apply(A →apply→ A)も同じ。
- `Inlet::bind` の中身はもともと `Mutex` と `AtomicBool` だけなので、`&self` で書ける。Step 1 で `Inlet::bind` を `&self` にし、`Process` トレイトに次を足す。

  ```rust
  /// apply 接続で値を受け取る (docs/spec/conditional-dataflow.md §3)。
  /// inlet のバッファに入れて updated フラグを立てるだけで、実行しない。読み出しロックで呼ぶ
  fn apply_by(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
      Err(anyhow!("apply_by is not supported by Process({})", self.identifier()))
  }
  ```

  `ProcessImpl` と `ProcessProxy` は実装しなければならない。`ProcessImpl::p_apply` は `apply_by` を呼ぶだけにしてよい。
- ブローカーの受け口(`process/p_apply`・`container_process/p_apply`)も、Step 1 から読み出しロックで `apply_by` を呼ぶ。System をまたぐ輪でも止まらないようにするため。
- `DestinationConnection::push` は、接続の型が Apply なら `destination_process.lock()?.apply_by(arg_name, value)` を呼ぶ。

### 3.3 作り方と表示

| 場所 | 書き方 |
|---|---|
| conf | `connections` の 1 件に `connection_type: Apply`(`apply` でもよい) |
| CLI | `juiz connection create … --type apply`(今の `--type push` / `pull` と同じ並び) |
| ブローカー API | `connection/create` の `connection_type` に `"apply"` |
| pyjuiz | 接続を作る関数の型の引数に `"apply"` を受け付ける(Step 1 の時点で pyjuiz に接続を作る関数は無いので、作るときにこうする) |
| 管理画面 | 図の線は push・pull と同じ色の**点線**(`.dedge-apply`、`stroke-dasharray: 2 3`)。ラベルは「拘束」(push は「押込」、pull は「引込」)。接続メニューの種類に「拘束」を足し、説明は「送り元が実行されたら、その出力を送り先の引数に拘束する。送り先は実行しない」。切断もできる |

### 3.4 ブローカー越し

- 送り先が別の System にあるとき、送り手の `ProcessProxy::apply_by` は相手の `process_p_apply`(Container の Process なら `container_process_p_apply`)を呼ぶ。新しいブローカー API は足さない。
- 受け手の側の inlet には Apply の `SourceConnection` が入る。`collect_value` は Pull だけを pull するので、受け手は何もしない(今の push の受け手と同じ)。
- 古い相手との組み合わせは §7.2。

片端が別の System にある接続(push・apply・pull)の作り方と外し方(#775):

- 接続を作る System は、自分の端を `core` の ID のまま、`ConnectionManifest` の `requester_system` に自分の UUID を入れて相手に送る。受けた System は、その UUID の System(マスターシステム・サブシステム)へのブローカーの ID に直してから接続を作る。つながっていない System からならエラーにする。`requester_system` は juiz が付けるもので、profile には出さない。
- 手元の側を先につなぐ。相手の側で失敗したら手元の側を外し、片側だけの接続を残さない。
- `connection/destroy` は、手元の側を外してから、param `requester_system` を付けて相手の側にも回す。相手に届かないときと、相手がつながっている System でないとき(別々の juiz を `juiz connection create` でつないだ接続など)は、手元の側だけを外して成功とする。
- 相手への問い合わせは CoreBroker のロックを外して行う。push は読み出しロックで受ける(System の間を行って戻る push で止まらないように)。

### 3.5 ブローカー越しの pull(#775)

- 上流が別の System にあるとき、下流の `ProcessProxy` はブローカー API を 2 つ使う。どちらも ContainerProcess の ID も受ける。
  - `process/is_updated`: 上流の `is_updated`。下流の memo を使ってよいかと、`run_on: updated` の判定(§5.2)に使う。
  - `process/pull`: 上流を `invoke` して値を返す。上流の出力側の接続には送らない(§3.1 の `invoke` と同じ)。
- 受ける System は、CoreBroker のロックを外してから上流を呼ぶ。上流の実行が長いときや、上流がさらに別の System から pull するとき(主系 → 副系 → 主系など)に、ほかの要求を止めないため。
- 上流の System に届かないときは、System の中の pull の失敗と同じに、ログに ERROR を出して前に集めた値(無ければ既定値)で動く。`run_on: updated` では新しい入力があるとは数えない。
- `case` は System の中と同じく下流の側で当てはめる(§10.2)。
- pull で輪を作ってはならない(System の中と同じ)。

## 4. 値なし(Step 2)

### 4.1 値なしになる条件

Process の結果は、次のどちらかのとき **値なし** になる。

1. **省略可能な戻り値**を宣言した Process(`output_schema` が `T?`)の本体関数が null を返したとき。
2. その Process が**短絡**したとき(§4.3)。戻り値の型は問わない(`Pose` と宣言した Process でも、短絡すれば値なし)。

次のときは値なしに**ならない**(今のまま、null は普通の値として流れる)。

- 戻り値が `void`(`output_schema` の `avro` が `"null"`)の Process が null を返したとき。
- 戻り値の型なし(`output_schema` を持たない)の Process が null を返したとき。

void・型なしの Process が null を push して下流を動かす今の構成(void の Process を引き金にするもの)を壊さないためである。

### 4.2 接続ごとの扱い

上流の結果が値なしで、受け手の引数が省略可能でないとき:

| 接続 | 上流が値なしのとき |
|---|---|
| push | 送らない。下流を execute しない |
| apply | 送らない。下流のバッファは前の値のまま、updated フラグも立てない |
| pull | 下流は短絡する(§4.3) |

受け手の引数が**省略可能**(`U?`)なら、値なしは「null という正当な値」として扱い、上の表を使わない。push は null を送って下流を実行し、apply は null をバッファに入れて updated を立て、pull は null を渡して本体を呼ぶ。受け手が null を受け取ると宣言している以上、null を届けるのが自然だからである(計画書 §3 の 3 の「受け取る引数の型が `T?` のときは短絡せず null を渡して呼ぶ」を、push・apply にも同じく当てはめた)。

- 受け手の引数が省略可能かどうかは、送り手が**最初に値なしを送ろうとしたとき**に受け手の profile の引数の `schema` から決め、接続に覚えておく(`DestinationConnectionImpl` の中。`ConnectionManifest` の通信の形は変えない)。profile を取れなければ省略可能でないとみなし、覚えずに次の値なしでもう一度問い合わせる。pull の側は、inlet が自分の引数の `schema` を見る(Process を作るときに決める)。
  - Step 2 の実装で決めた: 接続を作るときは送り手を書き込みロックしているので、自分自身への接続では受け手の profile を取れない(同じ Process をロックし直すことになる)。値なしを送らない接続は問い合わせもしない。
- 型なしの引数は省略可能でないとみなす(§2)。省略可能な戻り値の上流を型なしの引数につなぐと、値なしの周期は送られない。

### 4.3 短絡(pull)

Process が invoke で引数を集めたとき(`collect_values`、push_by の `collect_values_exclude` も同じ)、次をすべて満たす inlet が 1 つでもあれば、その Process は **短絡** する。

- その inlet に Pull の接続が 1 つ以上ある。
- その inlet の Pull の接続が、エラーにならなかったものすべてで値なしを返した(1 つでも値を返したら、今のとおり後の接続の値を使う。値なしを返した接続はバッファを書き換えない)。引数が省略可能なら、値なしは印を外した null としてふつうの値と同じにバッファへ書く(§4.2)。
- その inlet の引数が省略可能でない。

短絡したとき:

- 本体関数を呼ばない。
- 自分の結果は値なしになる。値なしは §4.2 の規則で、その先の push・apply・pull にも同じように伝わる。
- この invoke の `collect_value` で下ろした inlet の updated フラグを、元に戻す(計画書 §3 の「updated は下ろさない」)。apply・`p_apply` で届いた値は、まだ使われていないので「新しい」ままにする。次の周期でもう一度 pull し直す。
- memo は書き換えない(§4.4)。

### 4.4 memo・`last_output_none`

`ProcessImpl` に「直近の結果が値なしだった」ことを表すフラグ `last_output_none`(既定 false)を足す。

| 直近の結果 | memo | `last_output_none` |
|---|---|---|
| 値(値なしでない) | 今のとおり(`use_memo` なら書く) | false にする |
| 値なし(§4.1 の 1・2) | **書き換えない**(前の値のまま) | true にする |

- `get_output` は memo を返す(前の値)。管理画面で「最後に出た値」を見られるようにするため(計画書 §5 の 3)。
- `invoke` で memo を使う場面(memo が空でなく、updated でもないとき)、`last_output_none` が true なら memo ではなく値なしを返す。前の値を「今回の値」として下流に渡さないため。
- `is_updated` の「memo が空なら updated」の判定は、「memo が空**で、かつ** `last_output_none` が false」に変える。一度も値を出していない Process が値なしを返し続けても、毎回 updated にならないようにするため。ただし `use_memo: false` の Process は今のとおり memo が空のままなので、毎回 updated になる。
- `execute` の戻り値(EC が受け取るもの)は、結果そのもの(値なしなら値なし)。

### 4.5 `call` との違い

`call`・`call_partial` は要求応答で、接続も memo も使わない(今のまま)。省略可能な戻り値の Process が null を返したら、呼び手には null がそのまま返る。値なしの印も `last_output_none` も、`call` では付けない・変えない。

### 4.6 値なしの印

- 値なしは、null の `Capsule` に印を付けて表す。印は `Capsule` の `option` のキー `juiz.none`(値 `"true"`)とする。null 以外に印を付けてはならない。
- 受け手が「値なしか」を判定するときは、印を見る。印のない null は普通の null(void・型なしの Process の結果、§4.1)。
- 本体関数に渡す引数(省略可能な引数に null として届くとき)からは印を外す。言語の側には印は見えない。
- ブローカー越しの pull(`process/pull`、§3.5)の応答では、値なしを `{"juiz.none": true}` という中身で表し、受けた側で印の付いた null に戻す(#775 で決めた)。`Capsule` の `option` はブローカーの種類によっては運ばれないので、どの種類でも同じになるように中身で運ぶ。印のない null はそのまま null で届く。
- ブローカー越しの push・apply の受け手が省略可能かどうか(§4.2)は、送り手が相手の profile(`process/profile`)を取って決める。新しいブローカー API は足さない。
- HTTP などで Process を `invoke`・`execute` した応答(要求応答で、接続ではない)は、値なしなら null になる。
- push・apply の送り手は値なしを送らないので、push・apply では印はブローカーを越えない(受け手が省略可能な引数のときに送る null にも印は付けない)。

### 4.7 接続時の型検査

datatype.md §7.2 の規則 7 は「W が `T?`、R が `U`(省略不可)は互換でない」としている。値なしは送られず、短絡されるので、**push・pull・apply の接続を作るときに限り**、これを「`T` と `U` が互換なら互換」に変える(datatype.md §7.2 の規則 7 に注記した。実装は Step 2 で、そのとき datatype.md §8 の接続時の行も直す)。

- Topic の publish / subscribe の検査、Composite の定義時の検査(C8)は今のまま(互換でない)。Composite の中では値なしの規則を使わないため(§4.8)。
- W が `null`(void)、R が `U` は今のまま互換でない。

### 4.8 Composite・Topic・Container

- **Container の Process** は `ProcessImpl` なので、ふつうの Process と同じ規則に従う。
- **Composite** の外側の接続には、ふつうの Process と同じ規則を使う(Composite の `output_schema` は根のノードの戻り値)。Composite の中の式の評価では値なしの規則を使わない。子が null を返したら、今のとおり null が次のノードに渡る。中で分岐したいときは `match`(composition.md §3.5)を使う。match の `on` の子が null を返したら null の枝として扱い、当てはまらない枝の match の結果も null として親に渡る(値なしにはしない)。
- 根が match で、結果の型が省略可能(composition.md §3.5.4)な Composite は、`T?` を返す Process と同じく、null を返した周期が外側の接続から見て値なしになる。
- **Topic** は今のまま。publish する Process の値なしの周期は、Topic への push が送られないので、publish されない(§4.2 の push の規則からそうなる)。

## 5. `run_on: updated`(Step 3)

### 5.1 書き方

Process の manifest に `run_on` を足す。値は `always`(既定)か `updated`。

```yaml
processes:
  - type_name: relocalize
    name: relocalize0
    run_on: updated
```

- インスタンスの conf(`processes` の 1 件)に書く。Factory の manifest に書いてもよく、インスタンスに書いてあればインスタンスの値を使う。`ProcessManifest::CONF_KEYS` に足す(知らないキーの警告、#401 の対象にしない)。
- manifest・profile に出すのは `updated` のときだけ(`always` なら JSON には出さない。古いクライアントの見た目を変えないため)。
- 置き場所を Process にしたのは、1 つの EC に複数の Process が載るうえ、「値が来たときだけ意味がある」のは Process の性質だから(計画書 §5 の 1)。EC の bind 側には置かない。
- `always`・`updated` 以外の値(文字列でない値も)は、manifest を読むときのエラーにする(Step 3 の実装で決めた。書き間違いで黙って `always` にならないように)。
- Rust の `ProcessManifest` では `run_on: Option<RunOn>`。`None` は「書いていない」で、インスタンスの manifest を作るとき(`build_instance_manifest`)に Factory の値で埋める。既定の `always` は `run_on_value()` で読む(Step 3 の実装で決めた)。

### 5.2 新しい入力がある

Process に **新しい入力がある** のは、次のどれかのとき。

1. inlet のどれかの updated フラグが立っている(apply・`p_apply` で値が届き、まだ使っていない)。
2. inlet のどれかの Pull の接続の上流が `is_updated()` を返す。

Pull 以外の接続(push・apply)の上流の `is_updated` は数えない(Step 3 の実装で決めた。apply の上流は届けたときに updated フラグを立てるので足り、push は届いたときに実行済みのため)。

「memo が空」は数えない。一度も値が届いていない Process を、既定値で動かさないため。push で届いた値(`Inlet::store`)は updated フラグを立てないので数えないが、push はそれ自体が「すぐ実行」なので問題にならない(§5.3)。

### 5.3 動き

`run_on: updated` の Process は:

- **EC からの `execute`**: 新しい入力がなければ、何もしない。本体を呼ばず、memo も `last_output_none` も変えず、下流へ push・apply しない(memo を送り直さない)。戻り値は値なし。新しい入力があれば、今の `execute` と同じ(invoke して push・apply する)。
- **push で動かされたとき(`push_by`)**: `run_on` に関係なく、今のとおり実行する。
- **pull されたとき(`invoke`)**: `run_on` に関係なく、今のとおり(memo の規則と §4.4)。
- **`call`・`call_partial`**: 関係なく、今のとおり。

`run_on: always`(既定)の Process の動きは変えない。

### 5.4 短絡との組み合わせ

新しい入力があって execute したが短絡したとき、§4.3 で updated フラグが戻るので、次の周期も「新しい入力がある」になり、もう一度 pull し直す。上流が値を出すまで、周期ごとに pull し直す(上流は memo を返すので、上流の入力が変わらなければ上流の本体は呼ばれない)。

## 6. 表示(profile と管理画面)

- `ProcessProfile` に `last_output_none: bool` を足す(Step 2)。true のときだけ JSON に出す。CLI の `juiz process profile` にもそのまま出る。
- 管理画面は `last_output_none` が true の Process の出力(プロパティの出力の値、図のノードの出力の表示)を薄く表示し、「直近の実行は値なし(表示は前の値)」と添える。値は消さない(計画書 §5 の 3)。
  - Step 2 の時点の管理画面は出力の値を出していないので、図のノードの出力の弧を薄い破線にして「値なし」と添え(弧の上の説明に上の文)、プロパティの「出力」の節に「前回の実行」の行を足して「前回の実行は値なし(表示は前の値)」と出す(同梱フォントに「近」が無いので、画面の言葉は「前回」にした)。
- `run_on: updated` の Process は、プロパティの表に「実行の条件: 新しい入力があるときだけ」を出す(Step 3)。
  - 同梱フォントに「条」「件」が無いので、画面の言葉は「実行するとき: 新しい入力があるときだけ」にした(Step 3 の実装で決めた)。`juiz process profile` には `run_on: updated` がそのまま出る。

## 7. 互換性

### 7.1 知らない接続の型

今は conf・ブローカー API の `connection_type` に知らない文字列を書くと `Unknown` の接続が黙って作られ、何も送らない(CLI の `juiz connection create` だけは弾いている)。Step 1 から、**接続を作るとき(`ConnectionBuilder::connect`)に `Unknown` をエラーにする**(`JuizError::ConnectionTypeError`)。conf なら、ほかの接続の作成の失敗と同じ扱いになる。

### 7.2 古い juiz との接続

| 組み合わせ | 動き |
|---|---|
| 送り手が新しく、受け手が古い | 受け手の inlet は Apply を `Unknown` として記録するだけ(Pull 以外は何もしない)。送り手は相手の `process_p_apply` を呼ぶので、apply は動く。ただし古い受け手は `p_apply` を書き込みロックで受けるので、System をまたいで apply の輪を作ると止まることがある(§3.2) |
| 送り手が古い | 古い送り手は `apply` を `Unknown` と読み、黙って何も送らない。古い版は直せない |
| 系をまたぐ pull(§3.5) | 両方の System が `process/is_updated`・`process/pull` を持つ版でなければ使えない。古い相手とは接続を作れない(#775) |

- apply・値なし・`run_on` を使う System の**最低版**(Step 4 で出す版、0.6.0 の予定)を、公式サイトのガイドに書く(Step 4)。それ以上の手当てはしない。

## 8. 各言語の `T?` の null

新しい書き方は足さない。datatype.md §11 の対応のとおり、省略可能な戻り値を宣言して null を返す。

| 言語 | 戻り値の宣言 | 値なしを返す |
|---|---|---|
| Rust | `Option<T>` | `None` |
| Python | `T \| None`(`Optional[T]`) | `None` |
| C++ | `returns<std::optional<T>>()` と、関数の戻り値 `std::optional<T>` | `std::nullopt` |
| Haskell | `Maybe T` | `Nothing` |
| Zig | `?T` | `null` |

- 戻り値が型付き(`output_schema` を持つ)でなければ、§4.1 の 1 に当たらない。各言語の SDK が上の宣言から `output_schema` に `T?` を出すことを、Step 2(Rust・Python)と Step 4(C++・Haskell・Zig のサンプル)で確かめる。出ていなければその Step で直す。
- Rust: `#[juiz_process]` 系の `JuizResult<Option<T>>` は、もとから `output_schema` が `T?` になる(Step 2 で確かめた)。
- C++・Haskell・Zig(Step 4 で SDK に足した。テストは `juiz_core/tests/integration/datatype/optional_return.rs`。T は型付きの型だけ):
  - C++: manifest に `.returns<std::optional<T>>()` と書くと `output_schema` が `T?` になり、関数の `std::nullopt` は null になる。C++ の関数は前から `std::optional<R>` を返し、`std::nullopt` はエラー(`JUIZ_PROCESS_FUNCTION_NULL_OPT_RETURNED`)だったので、`returns<std::optional<T>>()` と書いたときだけ null にする(書かなければ今のままエラー)。`TypeInfo` は作ったときの Avro の JSON を覚え(`avro_json()`)、`T?` の型は `["null", <T の Avro>]` から作る。
  - Haskell: 関数の結果を `Maybe T` にすると、`output_schema` が `T?` になる(`ToCapsule (Maybe a)` の `toCapsuleType`)。`TypeInfo` に、使うときに作る `T?` の型(`typeInfoOptional`、遅延)を足した。引数の `Maybe T` は今のまま型なし。
  - Zig: 関数の戻り値を `?T` にすると、`output_schema` が `T?` になる(`datatype.isOptionalTyped`)。
- Python の型なしの戻り値(注釈なし、または `dataclass` を使わない dict)は型なしのまま。値なしにしたいときは生成コードの型か基本型で `T | None` と注釈する。
- Python の `T | None`・`typing.Optional[T]`(Step 2 で pyjuiz に足した):
  - T は juiz-idl が生成した型か、`int`・`float`・`bool`・`str`(それぞれ `long`・`double`・`boolean`・`string`)。ほかの型は今のとおり未対応の型のエラー。
  - 戻り値・引数のどちらにも使える。引数なら型付きの引数になり、Python の既定値が無いか `None` なら既定値は null。呼び出し時、None はそのまま、ほかは生成した型の値にして渡す。
  - pyjuiz は型参照を `{"avro": ["null", <T の avro>]}` だけで出す。表示名(`T?`)と指紋は、埋め込み Python のプラグインが manifest を読むときに avro から計算して埋める(Python に指紋の計算を持たないため)。`fingerprint` を持つ型参照はそのまま使う。
  - Python の Process の instance の conf の `use_memo` は今は効かず、memo を持たない(既存の制限)。§4.4 のとおり、memo を持たない Process は毎回 updated になる。

## 9. 例

§1 の例を conf で書くと次のようになる(型名・引数名は例。Step 4 のサンプルで実際に動かす)。

```yaml
processes:
  - type_name: odometry_integrator       # (twist, correction: Pose?) -> Pose?。閾値を超えた周期だけ hint を返す
    name: integrator0
  - type_name: relocalize                # (hint: Pose) -> Pose
    name: relocalize0
    run_on: updated                      # hint が届いた周期だけ動く
connections:
  - connection_type: Apply
    source: { name: integrator0, type_name: odometry_integrator }
    destination: { name: relocalize0, type_name: relocalize }
    arg_name: hint
  - connection_type: Apply
    source: { name: relocalize0, type_name: relocalize }
    destination: { name: integrator0, type_name: odometry_integrator }
    arg_name: correction
ecs:
  - { name: odom_ec, type_name: TimerEC, rate: 50.0, bind: [ { name: integrator0, type_name: odometry_integrator } ], auto_start: true }
  - { name: reloc_ec, type_name: TimerEC, rate: 1.0, bind: [ { name: relocalize0, type_name: relocalize } ], auto_start: true }
```

- integrator0 は 50 Hz で動き、ほとんどの周期で null(値なし)を返す。そのとき relocalize0 には何も送られない(§4.2)。
- 閾値を超えた周期だけ hint が relocalize0 のバッファに入り、updated が立つ(§3.1)。integrator0 の EC は relocalize0 の重い処理を待たない。
- relocalize0 は 1 Hz の周期のうち、hint が届いた周期だけ動く(§5)。結果は integrator0 の `correction` に apply され、integrator0 は次の周期で位置を直して積算を 0 に戻す。`correction` は省略可能な引数なので、relocalize0 から値が来ない間は既定値の null で動く。
- integrator0 と relocalize0 は apply の輪になるが、apply は読み出しロックで行うので止まらない(§3.2)。
- Step 4 のサンプル(juiz_examples_rust・juiz_examples_python の `relocalization.conf`)を動かすために、次も直した(Step 4 の実装で決めた):
  - `TimerEC` を juiz_core に組み込んだ(周期の違う EC を 2 つ使うため。前は ecs/timer_ec のプラグインだけで、pip・cargo の juiz には入っていなかった)。type_name は今と同じ `TimerEC`。conf の `ec_factories` で同じ type_name のプラグインを読み込んだときは、main_loop_ec と同じくプラグインを使う。
  - conf の `connections` の `source`・`destination` に `container_name` を書けるようにした(ecs の `bind` と同じ。前は無視され、ContainerProcess を名前でつなげなかった)。
  - Python の Component の manifest の型参照(`T | None`)にも、Process と同じく指紋を埋める。Component の `option.pythonpath` は、Process と同じくプラグインのファイルのあるディレクトリからの相対にした(前はファイルからの相対で効かなかった)。

## 10. 接続の `case`(Step 5)

### 10.1 意味

戻り値がレコードの union(datatype.md §3.5)の Process から、**枝ごとに流し先を分ける**。接続に `case: <レコードの完全名>` を付けると、上流の結果がその枝のときだけ、包みを外した中身(レコードの辞書)を流す。1 つの出口から `case` の違う接続を並べると、パターンマッチになる。

```text
record Relocalize { Pose hint; }
record Hold { string reason; }
union Decision { null, Relocalize, Hold };

process Decision decide(...);

decide --apply, case: robot.nav.Relocalize--> relocalize(hint: Relocalize)   // Relocalize のときだけ届く
decide --push,  case: robot.nav.Hold      --> log_hold(msg: Hold)            // Hold のときだけ動く
                                                                           // null のときはどちらにも値なし
```

Process は「どの種類の結果か」を値で返すだけで、どこを動かすかは接続が決める(§1 の方針 1)。

### 10.2 枝が合うか

上流の結果 v と接続の `case` c について:

| v | 扱い |
|---|---|
| 鍵 1 つのオブジェクトで、鍵が c と同じ | **合う**。中身(鍵の値)を流す |
| 鍵 1 つのオブジェクトで、鍵が c と違う | **合わない**。この接続にとって値なし |
| 値なし(§4.1。null の枝、短絡) | 値なし(今のまま) |
| それ以外(包んでいない値など。上流が型と違う値を返した) | 合わないとして扱い、警告をログに出す |

- 合わないときは、**この接続にとっての値なし**として §4.2 の規則をそのまま使う。push は送らず下流を execute しない、apply は送らず updated も立てない、pull は下流を短絡する(§4.3)。受け手の引数が省略可能(`U?`)なら null を届ける(§4.2)。
- 合わないことは接続ごとの判定で、上流の結果そのものは値なしにならない。上流の memo・`last_output_none`(§4.4)は、結果が値なしだったときだけ今のとおり変わる。
- 鍵の比較は完全名の文字列の一致だけ(別名は使わない。書く側はいつも完全名で包む、datatype.md §4)。
- pull の `case` は、下流の inlet が上流の invoke の結果に当てはめる。上流の memo はそのまま使える(結果の値は同じで、選ぶのは接続)。
- `run_on: updated`(§5)の下流は、合わない周期には apply で updated が立たないので動かない。

### 10.3 書き方

- `ConnectionManifest` に `case`(完全名の文字列、省略可能)を足す。書いたときだけ manifest・profile の JSON に出す。
- conf の `connections` の要素に `case: robot.nav.Relocalize`。
- CLI: `juiz connection create ... --case robot.nav.Relocalize`。
- 管理画面: 線のラベルに `case: <名前空間を除いた名前>`(完全名は線の説明に)。接続の作成メニューは、上流の戻り値がレコードの union なら枝を選べる(「選ばない」もある)。
- 接続の識別子は今のまま(`case` を含めない)。同じ上流・下流・引数の組に `case` だけ違う接続を 2 本は作れない(今のとおり、同じ識別子の接続はエラー)。

### 10.4 接続を作るときの検査

`case` を付けた接続を作るとき(`ConnectionBuilder::connect`)、次のどれかならエラーにする(`JuizError::ConnectionCaseError { case, reason }`)。

- 上流の戻り値が型なし、またはレコードの union(省略可能な union を含む)でない。
- 上流の戻り値の union の枝に、`case` と同じ完全名のレコードがない。
- 接続の型が Push・Pull・Apply のどれでもない。

型の検査(datatype.md §8)は、`case` の枝のレコードを W、受け手の引数を R として行う。R がレコードの union なら、datatype.md §7.2 の規則 10 のとおり互換でない(中身は包まずに届くため)。R が `any`・型なしなら今のとおり検査しない。

`case` のない接続は今のまま。レコードの union の値を包んだまま送り、受け手がレコードの union(規則 10 で互換)・`any`・型なしなら届く。受け手がレコードなら接続を作るときに互換でないエラーになる。

### 10.5 ブローカー越しと古い juiz

- 枝を選ぶのは送り手(push・apply)と、pull の受け手の inlet。どちらも自分の System の中で選ぶので、**新しいブローカー API は足さない**。接続を作るブローカー API の manifest に `case` が載る。
- 古い juiz は `case` を知らず読み飛ばすので、枝を選ばずに全部送る。受け手がレコードなら、包んだ値が届いて型変換のエラーになる。`case` を使う System の最低版(Step 5.4 で出す版、0.7.0)を公式サイトのガイドに書き、それ以上の手当てはしない(§7.2 と同じ扱い)。

### 10.6 Topic・Composite

- **Topic** には `case` を付けない(Topic の publish・subscribe は接続ではないため)。レコードの union を Topic に流すことはできるが、選ぶのは受け手の Process の中になる。
- **Composite** の外側の接続には、ふつうの接続と同じく `case` を付けられる(Composite の `output_schema` は根のノードの戻り値、根が match ならその結果の型)。Composite の中の式で枝を分けるのは `match`(Step 6、#650、composition.md §3.5)。
- `match` と `case` の違い: `case` は接続ごとに流し先を選び、合わない枝はその接続にとっての値なしになる(警告つきで型と違う値も値なし)。`match` は 1 回の `call` の中で次に評価する式を選び、当てはまらない枝は null、型と違う値はエラー(composition.md §5.1)。どちらも鍵の比較は完全名の文字列の一致だけ。

## 11. Step との対応とテスト

| Step | 実装すること | テスト |
|---|---|---|
| 1 apply(#645) | §3 全部、§7.1 | apply で下流が実行されないこと、updated が立ち次の execute で使われること、pull の下流の memo が無効になること、apply の輪と自分自身への apply で止まらないこと、ブローカー越し(http・ipc)、`Unknown` の作成がエラーになること、管理画面の線とメニュー |
| 2 値なし(#646) | §4 全部、§6 の `last_output_none`、接続時の型検査の変更(§4.7) | push・apply・pull の 3 種類 × 受け手の引数が `U` / `U?` の 6 通り、void・型なしの Process の null が今のまま流れること、短絡の伝わり、memo と `get_output`、updated フラグが戻ること。Rust(`juiz_core/tests/integration/core/none_value.rs`)と Python(`datatype/python_none.rs`)で。ブローカー越しの pull は #775 で足した(§3.5。`core/cross_system_connection.rs`) |
| 3 `run_on`(#647) | §5 全部、§6 の表示 | 新しい入力がない周期に何もしないこと(本体を呼ばない・push しない)、apply・`p_apply` で届いた周期だけ動くこと、push_by・invoke・call は `run_on` に関係ないこと、短絡との組み合わせ(§5.4) |
| 4 サンプルとサイト(#648) | §9 の例(まず Rust と Python。C++・Haskell・Zig は §8 の確認)、公式サイトのガイド節、最低版(§7.2)。リリースはここ | サンプルの CI |
| 5.0 仕様書(#699) | この文書の §10 と datatype.md の §3.5・§4・§7.2・§9.2・§11.1 | — |
| 5.1 型と Rust(#700) | datatype.md §3.5〜§11.1 の型・JIDL・Rust・JSON Schema・TypeScript | 読み書き・検査・互換性・指紋、JIDL の構文、生成コードの往復、`#[derive(JuizType)]` と JIDL の指紋の一致 |
| 5.2 接続の `case`(#701) | §10 全部 | push・apply・pull × 枝が合う / 合わない / null × 受け手 `U` / `U?`、接続を作るときのエラー、`case` のない接続、ブローカー越しの push・apply、conf・CLI・管理画面 |
| 5.3 ほかの言語(#702) | datatype.md §11.1 の Python・C++・Haskell・Zig | 各言語の生成コードの往復と、レコードの union を返す Process |
| 5.4 サンプルとサイト(#703) | §10.1 の例を Rust と Python のサンプルに、公式サイトのガイド節、最低版(§10.5)。リリースはここ | サンプルの CI |
| 6.0 仕様書(#719) | composition.md の §3.5 と match の項、この文書の §4.8・§10.6 | — |
| 6.1 SDK と core(#720) | composition.md §3.5・§4・§5・§6 の match | 枝 × 当てはまる / 当てはまらない / null / `default`、入れ子、`ref`、型のエラー、外側の接続で値なしになること |
| 6.2 表示(#721) | composition.md §8.3 の match の表示(CLI・管理画面)、pyjuiz で読めること | CLI の木、管理画面 |
| 6.3 サンプルとサイト(#722) | composition.md §3.5 の例を Rust と Python のサンプルに(Step 5.4 の navigation_action を Composite にしたもの)、公式サイトのガイド節、最低版(composition.md §11)。リリースはここ | サンプルの CI |

## 12. 対象外(後の Step か、未定)

- レコード以外を入れた union と、それに対する `case`(datatype.md §14)。
- Topic の `case`(§10.6)。
- Composite の `match` の対象外のもの(composition.md §13): `ref` のフィールドの取り出し、`then` の `expose`、レコードの union 以外での分岐、枝ごとに違う型を union にまとめること。
- apply のキュー(届いた値をすべて順に処理すること)。バッファは 1 つで、後の値が勝つ(§3.1)。
- Topic を省略可能な型で publish・subscribe すること(§4.7・§4.8)。
