# pion 設計

変更したファイルから、影響を受けるテストだけを選ぶ。crate の間だけでなく、crate
の中の単体テストや API テストも、変更と関係ないものは流さない。

## ビジョン

Pion が目指すのは、大規模なワークスペースのどこに変更の影響が届くかを、コードの意味に
沿って辿れるようにすること。差分を起点に、どの定義を呼ぶか、どの型や実装を使うか、どの
スキーマや設定を読むかを辿り、その先にある API や検証までを一つの依存グラフで見渡せる
ようにする。Pion Space では、コードレビューや設計変更の際に、つながりの根拠を参照箇所
まで遡れるようにする。

### 規模が大きくなっても検証を回せるようにする

単体テストや API シナリオに加え、形式検証の証明やモデル検査が CI に増えると、一つの
変更に対して実行する検証の負荷も増える。検証ジョブを依存グラフに結び、どのジョブが
影響を受けるか、どれを先に実行すると早くフィードバックが得られるか、その判断の理由を
説明できるようにする。

例えば、残高更新の実装を変えたときに、返金の API シナリオと、残高の不変条件を検証する
ジョブの両方に辿り着けるようにする。仕様やモデルの変更からも、その不変条件を確認する
ジョブに辿れるようにする。

```mermaid
flowchart LR
    A["残高更新の実装"] --> B["返金 API のハンドラ"]
    B --> C["返金の API シナリオ"]
    A --> D["残高の不変条件を検証するジョブ"]
    E["不変条件の仕様・モデル"] --> D
```

### 判断の根拠を見せ、実測で確かめる

関係を裏付ける参照やジョブが宣言した入力を記録し、依存が分からない箇所も見えるように
する。未知の依存が選定に影響しうる場合は、広い範囲の検証を実行し、その理由を示す。
実際の大規模ワークスペースで、参照データの生成・復元と計画を含めた CI の待ち時間、
最初の失敗が返るまでの時間、全件実行との照合で判明した選び漏れを測る。

現在の Pion は Rust ワークスペースの crate、テスト、API シナリオを選定し、参照経路を
表示できる。形式検証ジョブや仕様・モデルとの連携は、同じ依存グラフを拡張する今後の
設計目標とする。

## 目的

1. **依存を正しく理解する。** 手書きの glob ではなく、Cargo の依存グラフと、コードの
   参照グラフ（誰が何を参照しているか）から判定する。
2. **関係のないテストを流さない。** crate 単位で止めず、crate の中の単体テストと API
   テストまで絞る。
3. **選び漏れを測る。** 絞った結果が正しかったかを、全テストを流す CI の結果と
   突き合わせて数字にする。

## 3段の解像度

粗い段から順に絞る。細かい段で辿れなければ、1つ上の段に戻る。

| 段 | 問い | 情報源 | 状態 |
| --- | --- | --- | --- |
| L1 crate の間 | この変更で、どの crate の振る舞いが変わりうるか | `cargo metadata` の依存グラフ（guppy） | 実装済み |
| L2 crate の中 | 単体テストのうち、変えた関数や型に依存するのはどれか | rust-analyzer の索引（SCIP）から作る参照グラフ | 実装済み |
| L3 API テスト | シナリオのうち、変えた関数や型に依存する endpoint を叩くのはどれか | シナリオの method と path → handler → 参照グラフ | 実装済み（GraphQL は名前による推測） |

## L1：crate の間

`WorkspaceGraph` が `cargo metadata` を読み、変更した crate から依存を逆向きに辿る。

- 通常の依存と build の依存は、推移的に辿る。
- dev の依存は、最後の1段だけ辿る。ある crate のテストはその crate の dev の依存を
  link するが、その crate に依存する側には伝わらない。
- `Cargo.lock`、root の `Cargo.toml`、`rust-toolchain.toml`、`clippy.toml`、`.cargo/`
  は全 crate に効くものとして扱う。
- どの crate にも属さないファイルは、何も選ばず `uncovered` に載せる。deploy を
  gate する呼び出し側は、`--deny-uncovered` でこれを失敗にできる。

### tachyon-apps で測った結果（2026-11-21）

172 crate の workspace で、1回の実行は約1秒。直近 60 commit を1つずつ当てた。

| 結果 | commit 数 |
| --- | --- |
| crate を1つも選ばない（CI や docs だけの変更） | 30 |
| 全 172 crate（`Cargo.lock` など workspace 全体に効く変更） | 14 |
| 一部の crate | 16 |

一部を選んだ 16 commit では、変更した crate は中央値 1.5、選んだ crate は中央値 24
（最小 1、最大 58）。全 crate を流す場合の約 14% になる。

`Cargo.lock` の変更で全 crate に戻る 14 commit は、その後の対応で絞れるようにした。
lock のどの package の解決が変わったかを見て、それに依存する crate だけを選ぶ。

## L2：crate の中

Rust は crate を1つの単位として compile するので、crate の中の依存は、コードを解析
して辿る。

### 何で辿るか

| 方法 | わかること | 限界 |
| --- | --- | --- |
| `syn`（構文木だけ） | module の `use` 関係 | 名前解決も型推論もしない。method 呼び出しの先や trait の実装がわからない |
| rust-analyzer の索引（SCIP） | 名前解決と型推論を済ませた「定義」と「参照」。関数・型・定数の単位 | `dyn Trait` 越しの呼び出しは、実装ではなく trait の method への参照になる |
| rustc の内部（MIR） | 単相化した後の正確な呼び出し関係 | 不安定な内部 API に依存する |

採るのは rust-analyzer の索引。`rust-analyzer scip` が出す索引を読んでグラフを作る。

### 辿り方

1. 変更した行を、それを含む定義（関数・型・定数・impl）に対応させる。
2. その定義を参照している定義を、逆向きに辿る。
3. `#[test]` の関数に届いたら、そのテストを選ぶ。handler に届いたら、その endpoint
   を叩くシナリオを選ぶ。
4. 既定の参照レベルでは、変更した本体側の定義を一つずつ確認する。テストにも
   シナリオにも届かない定義があれば、その crate と、それに依存する crate のテストをすべて流す。
   複数の変更が同じテストに合流した場合は、説明に使う最短経路のほかに合流した
   経路も逆に辿り、それぞれの変更から到達できたことを確認する。

### 静的に辿れないところの規則

| 場面 | 規則 |
| --- | --- |
| `Arc<dyn Repository>` のような trait object 越しの呼び出し | trait の method への参照は、その trait の全部の実装への参照として扱う |
| trait の実装を変えた | その trait の method を参照している全部の定義に伝える |
| `sqlx::query!` の SQL、`include_str!` のファイル | macro の引数からファイルを読み取り、参照として足す。読めなければ crate 全部に戻す |
| 登録型の仕組み（route の一覧、DI の組み立て） | 組み立てをしている関数を変えたら、その binary の API テスト全部 |
| proc macro の実装を変えた | その macro を使っている crate 全部 |

### 索引から分かったこと

fixture と tachyon-apps に実際に rust-analyzer をかけて確かめた。

- 定義には、item 全体の範囲（属性・署名・本体）が付く。変更した行は、その行を含む
  一番内側の定義に対応させる。
- `#[test]` は、item の範囲の中に `test` という名前の属性 macro への参照として現れる。
  `tokio::test` や `sqlx::test` も同じ名前で拾える。
- trait の impl と trait の method を結ぶ情報は、索引には入っていない。symbol の文字列
  （`impl#[Type][Trait]method().` と `Trait#method().`）から結ぶ。trait は名前だけで
  書かれるので、同名の trait が複数あれば全部に結ぶ。
- 属性 macro の付いた関数の中に書いた item（`#[tokio::test]` の中の mock）は、外側の
  関数と同じ範囲を持つ。関数の中の item は外から名前で参照できないので、その範囲の
  中の変更と参照は、外側の関数（名前が最初に出てくる定義）のものとして扱う。
- macro が生成する method や書式指定からの `fmt` 呼び出しは索引に出ないことがある。
  そこで、索引と同じ revision の source から impl の対象型を調べ、索引でその型の
  定義が特定できれば、型の利用者へ辿る。対象は impl 内の macro、全分岐で同じ
  型名を使うローカルの `macro_rules!`、標準の `Debug` と `Display`。型を使うテストが
  実装を呼ぶとは限らず、逆に見逃しもあり得るので、全件実行と `audit` で確認する。
  [公開リポジトリでの比較結果](benchmarks.md)に選択数と見逃しを載せている。

### tachyon-apps で測った結果（2026-11-21）

172 crate、テスト約 17,000 件。

| 項目 | 結果 |
| --- | --- |
| 索引を作る時間 | 26 分（1,590 秒） |
| 索引を作るときの memory | 最大 19 GB |
| 索引の大きさ | 344 MB |
| 索引を読んで計画を出す時間 | 数秒（300 件の計画を含めて 5 秒） |

無作為に選んだ 300 行について、「この行を変えたら何が流れるか」を出した。

| 項目 | 結果 |
| --- | --- |
| 絞れた変更 | 300 件中 295 件。残り 5 件は crate 全部に戻った |
| テスト以外の code を変えたときに選ぶテスト | 中央値 6、75% 点 77、90% 点 347、最大 約 5,000 |
| crate 単位（L1）で全部流すことになる crate の数 | 中央値 6 |
| 選ぶシナリオ | 中央値 46（全 178 件） |

- 46 件は、handler に結べない request を含むシナリオ。その crate が影響を受けると
  必ず流れる。route の path が定数で書かれている箇所を読めるようにすると減る。
- テスト関数の中だけを変えた場合は、シナリオを流さない。
- rust-analyzer は `Encountered enclosing definition with no name` を 3,325 件出した。
  関数の中の item の「外側の定義」の名前を記録できなかった、という報告で、定義自体は
  索引に入っている。pion はその欄を読まない。`cargo pion index` は、こうした報告を
  種類ごとの件数にまとめ、全文は log に書く。

### 索引はどの revision で作るか

索引づくりに 26 分かかるので、変更のたびには作れない。main の commit ごとに CI で
1 回作り、変更は base の索引に対して計画する（`--scip-revision base`）。

- 変更した行は、変更前の行番号で、変更前の索引の定義に対応させる。
- 新しく足した code は、それを呼ぶために書き換えた既存の行から辿る。
- 既存の item の間に新しい item を足した場合は、その crate 全部に戻す。新しいテストを
  足す変更がこれに当たる。ここは次に絞りたいところ。
- 19 GB の memory が要るので、索引を作る runner は大きいものが要る。

### compiler から参照を取る（`pion-rustc`）

索引づくりの 26 分・19 GB を避けるため、参照を compiler 自身に書き出させる方法を
足した。`driver/` の `pion-rustc` を `RUSTC_WORKSPACE_WRAPPER` に指定すると、各 crate
をいつもどおり compile し、型検査が終わった時点で定義と参照を JSON に書き出す。
`cargo pion plan --refs <DIR>` がそれを読む。計画を作る部分は索引の場合と同じ。

tachyon-apps で測った結果（2026-11-21）:

| 項目 | 結果 |
| --- | --- |
| `cargo check --workspace --all-targets`（workspace の crate だけ） | 素の rustc で 130 秒、wrapper あり 120 秒 |
| 記録そのものにかかった時間 | 全 crate の合計で 15 秒 |
| 記録の大きさ | 851 MB（598 ファイル） |
| 記録に失敗した crate | なし |
| 記録を読んで 300 件の計画を出す時間 | 約 5 秒 |

索引より良くなる点:

- macro が生成した定義も node になる。derive の impl を通る呼び出しを辿れ、
  `#[derive(...)]` の行の変更は、それが生成した impl の変更として扱える。
- trait の呼び出しを、型が分かる限り、実際に呼ばれる impl まで解決する。trait の
  method に戻るのは、generic や `dyn Trait` 越しの呼び出しだけ。
- cargo は変わった crate だけ compile し直すので、記録もその分だけ更新される。

注意点:

- compiler の内部 API（`rustc_private`）を使うので、特定の nightly に結びつく。
  toolchain を上げるたびに手直しが要る。
- 記録に失敗した crate は、素の rustc でやり直す。build は wrapper なしと同じ結果に
  なる。失敗の目印を残し、pion はその crate を絞り込まずに全部流す。
- JSON が大きい。形式を詰める余地がある。

同じ 300 行での比較は [使い方ガイドのベンチマーク](usage.md#benchmark) にある。
compiler の記録のほうが選ぶテストがやや多く、「どのテストにも届かない変更」が
少ない（222 件中 86 件 → 220 件中 61 件）。
索引では見えなかった呼び出しを辿っているため。

## L3：API テスト

- シナリオの YAML には method と path が書いてある。これは静的に読める。
- path から handler への対応は、router の登録か OpenAPI の定義から作る。
- handler から先は、単体テストと同じ参照グラフを辿る。
- GraphQL は、シナリオの query に出てくる field から resolver の関数に対応させる。

## 差分がないときの設計レビュー

`cargo pion insights` と Pion Space の「設計レビュー」は、同じ参照グラフを二つの
向きに辿る。レビューで見つけた問題や Git の変更頻度はテストの選定条件に加えない。

- ファイル間の依存は「参照元 → 定義先」の向きに数える。複数の定義位置を持つ
  シンボルは除く。強連結成分ごとに、パス順で先頭のファイルを通る最短の循環を
  一つ示し、各辺に参照行と定義行を添える。画面ではファイル間の一方向の参照を
  仮に外し、残った辺だけで別の循環が成立するかを調べられる。
- テスト経路は「変更しうる定義 → 影響を受ける定義」の向きに示す。全テストを
  始点に逆向きの幅優先探索を一度行い、各定義に最寄りのテストへの次の一歩を保存する。
  API シナリオは解決できたハンドラから別に探索する。広く選ぶフォールバックは経路の
  根拠に含めない。経路の有無だけでは実行時のカバレッジは判断できない。
- `--history` を指定すると、どちらかを変えたコミットのうち両方を変えた割合を出す。
  静的な直接参照がない組を先に並べる。組を選ぶと、画面側で双方向の最短経路を
  それぞれ探索し、共通の直接参照先も示す。ファイルをまたぐ各段で別の関数を
  経由しうるため、関数の呼び出し順や同時変更の原因までは推定しない。

### 変更の影響を関数から調べる

ソースの下線付き行番号から関数を選ぶと、影響先と、到達できる Rust テストや
API シナリオを辿れる。設計レビューを閉じてソースに移った後も、元の検索条件と
選択に戻れる。生成したページそのものを使ってこの往復を CI で検査する。

- **索引と外部入力**。SCIP で統合テストの同名シンボルが衝突したときは、
  Cargo のテストターゲットと定義位置で区別できるものだけを分ける。Rust 構文木から
  埋め込み HTML、SQL ファイル、環境変数名、実行ファイルなどの参照位置を取り出す。
  実行時に決まる相対パスなどは未解決として残す。環境変数の値は記録しない。
- **唯一のテスト**。各定義に異なる Rust テストの ID を最大 2 件伝播する。
  2 件に達したら、それ以降の ID は判定を変えない。循環や同じテストへの複数の
  経路があっても、到達先が 0 件、1 件、2 件以上のどれかを区別できる。1 件の
  場合はそのテストを外すと静的な経路を失う。今回の実測で一つのテストにしか
  結び付かなかった関数も別に集計し、ほかのテストや API シナリオの有無を示す。
- **変異テスト**。`mutate` は差し替え候補を列挙する。`--execute` で一時コピーの
  テストを通してから、境界演算子の変更や埋め込み内容の削除を一つずつ試す。
  テスト集合が変わったりコンパイルに失敗したりした場合は検出成功に数えない。
- **依存ルール**。`--policy` の始点と終点の組ごとに、静的参照と解決済みの
  外部入力を使って禁止経路を調べる。間接依存も対象にすると最短経路を一つ示す。
  例外は端点に適用し、途中のファイルを通る経路も探索する。
- **改善候補**。変異後もテストが通る関数を優先する。その他は分岐の複雑さ、
  参照元の多さ、循環内への参照のどれかに、もう一つ以上の根拠がある場合に挙げる。
  変更頻度はファイル単位で示す。根拠を開いてから、テストの追加や分割を判断する。
- **時系列**。`--snapshot` に古い順に渡したレポートと現在のグラフを隣同士で比較する。
  ファイルの参照、循環グループ、テスト経路の増減を保存する。テスト経路の比較は
  同一ファイル内の一意なシンボル名で照合する。行の移動は追えるが改名は推定しない。
- **実行トレース**。`trace` は一時コピーに計測を挿入し、同期関数の呼び出しと
  対応できたテスト用バイナリの起動を数える。ソースが一致する定義を静的参照と
  比較する。同一テストで観測した呼び出しだけをつなぎ、テストから関数までの
  経路例を復元する。異なる入力や未計測の非同期処理で呼び出される可能性があるため、
  観測されなかった経路も残す。
- **仕様と検証**。`--checks` で実装・仕様・モデル・ビルドへの依存を宣言する。
  `plan` は変更や欠落からジョブを選定する。検証器は CI 側で実行し、
  `--check-results` で渡された結果にだけ、そのリビジョンと成否を表示する。

[実行例と制限](quality.md) に各コマンドの使い分けをまとめた。Pion 自身の
[依存ルール](review/pion-policy.toml)と[検証項目](review/pion-checks.toml)も試せる。

## モデル

型は `src/` にある。主なものは次のとおり。

```rust
// 変更（change.rs, git.rs）
struct ChangeSet { files: Vec<ChangedFile> }
struct ChangedFile { path: RepoPath, kind: FileKind }
enum FileKind { RustSource, CrateManifest, CrateData, WorkspaceGlobal, Outside }
struct ChangedLine { line, gap_to, text, addition_only }   // base 側か head 側の行番号

// L1（workspace.rs, lockfile.rs）
struct WorkspaceGraph { /* guppy */ }
enum LockChange { Packages(Vec<LockedPackage>), Everything }

// L2（scip.rs, symbols.rs）
struct Index { documents: Vec<Document> }                  // SCIP を自前で読む
struct ReferenceGraph { /* 定義 -> それが変わると影響を受ける定義 */ }
struct SymbolId(String);                                   // SCIP の symbol
struct TestCase { package: PackageName, name: Option<TestName> }

// L3（routes.rs, scenario.rs）
struct RouteTable { /* method, path -> handler */ }
struct Scenario { path, package, handlers: BTreeSet<SymbolId>, untraced: bool }

// 計画（plan.rs）
enum Selection { All, Tests(BTreeSet<TestName>) }
enum Reason { FileChanged, DependsOnCrate, DependsOnExternal, Reaches, FellBack }
enum FallbackCause { WorkspaceGlobal, NotInIndex, OutsideDefinitions, UnnamedTest }
enum ScenarioReason { FileChanged, Reaches, CrateNotNarrowed, Untraced }
struct TestPlan { crates, scenarios, uncovered }
```

選んだ理由は必ず `Reason` として残す。「このテストはなぜ流れたか」を説明でき、
絞れなかった理由（`FallbackCause`）を数えて、多いものから規則を足していける。

## 先にある道具

同じ問題を解こうとしている crate がある。依存には入れず、設計の参考にだけ使う。

| crate | 方法 | 参考にするところ |
| --- | --- | --- |
| `cargo-impact` | 静的。`syn` と rust-analyzer | trait の変更の分け方、`dyn Trait` の扱い、確からしさの段階 |
| `cargo-affected` | nextest でテストごとに coverage を取る | 型や定数の変更の戻し方、誤って選ぶ場合と選び漏れる場合を分けた説明 |
| `cargo-difftests` | テストごとの coverage | 更新が止まっている |

自作する理由：この道具は CI の中で、repo の全コードと deploy の権限の近くで動く。
利用者の少ない crate を入れると、その作者と、その依存の全部を信頼することになる。

## 段階

1. **L1（済み）。** crate の依存で選ぶ。nextest の filterset を出す。
2. **`Cargo.lock` の差分（済み）。** 解決が変わった package に依存する crate だけを選ぶ。
3. **参照グラフ（済み）。** rust-analyzer の索引を読み、trait の規則を入れた。
4. **crate の中を絞る（済み）。** `--scip` を付けたときに有効になる。
5. **API テストを絞る（済み）。** REST は route から、GraphQL は名前から handler を決める。
6. **選び漏れを数える（`audit` は済み、運用はこれから）。** 全テストを流す CI の結果と
   突き合わせ、選ばなかったのに失敗したテストを数える。この数字が十分小さいことを
   確かめてから、deploy の判定に使う。

## 次に直すところ

- 新しい item（新しいテスト）を足した変更を、crate 全部に戻さずに絞る。
- route の path が定数の箇所を読み、handler に結べないシナリオを減らす。
- root の `Cargo.toml` の変更を、変わった依存を使う crate だけに絞る。
- compiler の記録（`pion-rustc`）を CI の check に組み込み、索引づくりをやめる。
- 記録の JSON を小さくする（851 MB）。

## まだ確かめていないこと

- 選び漏れの実数。macro が生成する code を通る参照（`sqlx::query!`、`async_trait`、
  derive、GraphQL の derive）は辿れない場合がある。`audit` で実際の失敗と突き合わせる
  まで、数字はない。
- GraphQL の「field 名 → 同名の method」という対応が、実際の resolver とどれだけ
  合っているか。
- 索引を作る runner に必要な大きさと、CI での所要時間。
