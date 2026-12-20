[English](protocol.md) | **日本語**

# 通信プロトコル リファレンス

bot を書くために必要な「サーバと交わす JSON の形」を、**実装と一致する形で**まとめたものです。
型定義の一次ソースは [`src/wire/`](../src/wire/)、互換性は
[`tests/wire_contract.rs`](../tests/wire_contract.rs) で固定しています。他言語で bot を書くときも
ここを見れば実装できます。

> ⚠️ **entity_id は数値 (`u32`)** です。`"e-217"` のような文字列ではありません。
> プレイヤーは場面によって `"me"`/`"opp"` (視点) と `"p1"`/`"p2"` (固定 ID) を使い分けます。

---

## 1. 接続

- WebSocket: `wss://HOST/ai-battle/v1/connect` (TLS) または `ws://HOST:PORT/ai-battle/v1/connect` (平文)。
  公開アリーナは **`wss://arena.ptcgtools.com/ai-battle/v1/connect`** です (TLS はサーバの前段の
  リバースプロキシが終端し、平文のポートは一般には開いていない)。自分で動かすサーバは平文の
  `ws://HOST:PORT` で待ち受けます。
- **1 WebSocket テキストフレーム = 1 JSON オブジェクト**。
- WebSocket サブプロトコルヘッダ (`Sec-WebSocket-Protocol`) は**送らない** (サーバは negotiate しない)。
- フレームレベルの ping/pong は WebSocket ライブラリが自動応答 (アプリ層の `ping`/`pong` とは別物)。

接続したら最初に [`subscribe`](#subscribe-ai--sv) を送り、以降は受信メッセージに応答し続けます。

---

## 2. メッセージの基本

すべてのメッセージは `type` フィールドで種別を識別します (snake_case)。

| 方向 | `type` | 役割 |
|---|---|---|
| AI → SV | `subscribe` | 対戦に参加 / 再接続 |
| SV → AI | `subscribed` | 参加確認 |
| SV → AI | `event` | 局面変化通知 (両 AI へ) |
| SV → AI | `request` | 能動アクションの選択要求 |
| AI → SV | `response` | `request` への応答 |
| SV → AI | `prompt` | 解決中の選択要求 |
| AI → SV | `choice` | `prompt` への応答 |
| SV → AI | `ping` | 死活確認 |
| AI → SV | `pong` | 死活応答 |
| AI → SV | `resync` | `missing_from`〜`missing_to` の event を `replayed: true` で送り直してもらう。サーバが応答を待っている最中にも送れる (protocol 1.1.0 から) |
| SV → AI | `error` | エラー通知 |
| AI → SV | `options_query` | 選択肢の問い合わせ「この局面で何を選べるか」(専用の接続で送る。[§12](#12-選択肢の問い合わせ))。protocol 1.2.0 から |
| SV → AI | `options_result` | `options_query` の結果。protocol 1.2.0 から |

bot が最低限ハンドルすべきは **`request` / `prompt` / `event`(game_end) / `ping`** の 4 つです。

---

## 3. サーバ → AI (`ServerMessage`)

### `subscribed`

`subscribe` への応答。対戦が始まる合図。

```json
{
  "type": "subscribed",
  "protocol_version": "1.2.0",
  "match_id": "m-0001",
  "your_player": "p1",
  "server_current_seq": 0,
  "opponent": { "ai_id": "dragapult-yopifutto", "display_name": "..." },
  "time_control": {
    "kind": "correspondence",
    "main_ms": 0, "increment_ms": 0, "byoyomi_ms": 0, "hard_per_response_ms": 60000
  },
  "session_token": "..."
}
```

| キー | 型 | 説明 |
|---|---|---|
| `your_player` | `"p1"` \| `"p2"` | 自分の固定プレイヤー ID |
| `server_current_seq` | uint | 現在発番済みの最新 event seq |
| `opponent` | object | `{ai_id, display_name}` |
| `time_control` | object | `kind` = `sudden_death`/`increment`/`byoyomi`/`correspondence` + 各 `*_ms` |
| `session_token` | string | 再接続用トークン (空のこともある) |

### `request` — 能動アクションを選ぶ

自分の番、または割り込み判断が必要なとき。bot のメインの仕事はこれへの応答です。

```json
{
  "type": "request",
  "request_id": "r-0050",
  "resent": false,
  "state": { "...": "§5 state スキーマ" },
  "legal_actions": [
    { "id": "use_attack", "attack_index": 1 },
    { "id": "end_turn" }
  ],
  "clock": { "my_remaining_ms": 0, "opp_remaining_ms": 0, "running_for": "me" }
}
```

| キー | 型 | 説明 |
|---|---|---|
| `request_id` | string | 応答で参照する ID。同じ ID への応答は 1 回だけ |
| `resent` | bool | 再接続で再送された request なら `true` |
| `state` | object | 自分視点にマスクされた盤面 ([§5](#5-state-スキーマ)) |
| `legal_actions` | array | **取りうる全アクションの列挙** ([§6](#6-アクション-actiondto))。この中から 1 つ選ぶ |
| `clock` | object | 時計スナップショット ([§9](#9-clock)) |

→ [`response`](#response-ai--sv) で `legal_actions` のどれか 1 つをそのまま返す。

### `prompt` — 効果解決中の選択

`response` の後・次の `request` の前に挟まる、サーチ・ダメカン配分・コイン後の先攻後攻などの選択。

```json
{
  "type": "prompt",
  "request_id": "p-0050-1",
  "parent_request_id": "r-0050",
  "resent": false,
  "kind": "choose_from_zone",
  "zone": "my_deck",
  "options": [ { "entity_id": 77, "card": "budew" }, { "entity_id": 78 } ],
  "min": 1,
  "max": 1,
  "shuffle_after": true,
  "clock": { "my_remaining_ms": 0, "opp_remaining_ms": 0, "running_for": "me" }
}
```

| キー | 型 | 説明 |
|---|---|---|
| `request_id` | string | この prompt の ID (`choice` で参照) |
| `parent_request_id` | string | 起因となった request の ID (アクションの外の prompt、例えばポケモンチェック中のものは空) |
| `resent` | bool | 再接続や `illegal_choice` のあとに送り直された prompt なら `true` |
| `kind` | string | プロンプト種別 ([§7](#7-プロンプト-promptdto-と-応答)) |
| `min`, `max` | uint | 選ぶ個数の下限・上限 |
| `state` | object? | その時点のマスク盤面 (省略されることがある) |
| `shuffle_after` | bool? | 選択後にゾーンがシャッフルされるか |
| (kind 固有) | — | `options` / `targets` / `eligible` など ([§7](#7-プロンプト-promptdto-と-応答)) |

`kind` ごとのフィールドと応答方法は [§7](#7-プロンプト-promptdto-と-応答) を参照。
→ [`choice`](#choice-ai--sv) で答える。

prompt は自分の `response` の直後に来るとは限りません。**アクションの外**で、相手の番にも来るものが
あります: 番の終わり・ポケモンチェックでの効果の順番、ワザのダメージを受けたときにはたらく効果、
ベンチの上限が下がったときのベンチポケモンのトラッシュ、とるサイドの選択など。答え方は同じです。

### `event` — 局面変化通知

両 AI にブロードキャストされる状態変化。**bot が必ず見る必要があるのは `game_end` だけ**で、
他は無視しても対戦は成立します (盤面は次の `request.state` に反映される)。

```json
{
  "type": "event",
  "seq": 142,
  "actor": "opp",
  "timestamp_unix_ms": 0,
  "replayed": false,
  "kind": "attach_energy",
  "data": { "player": "p2", "energy": 217, "to": 12 }
}
```

| キー | 型 | 説明 |
|---|---|---|
| `seq` | uint | マッチ内の単調増加連番 (欠番なし) |
| `actor` | `"me"`\|`"opp"`\|`"system"` | 誰の行動か (受信者視点) |
| `replayed` | bool | 再接続の再生中なら `true` |
| `kind` | string | event 種別 ([§8](#8-イベント-eventdto)) |
| `data` | object? | kind 固有のペイロード (`turn_end` 等データ無しの kind では省略) |
| `clock` | object? | ターン境界等で同梱 |

**終局** (`kind: "game_end"`):

```json
{ "type": "event", "seq": 298, "actor": "system", "timestamp_unix_ms": 0,
  "replayed": false, "kind": "game_end",
  "data": { "winner": "p1", "reason": "PrizeTaken" } }
```

- `winner`: `"p1"` \| `"p2"`。引き分けなら省略 (キーなし)。
- `reason`: **自由文字列** (PascalCase)。現状サーバが出す値は `PrizeTaken` / `DeckOut` /
  `NoBenchOnKo` / `FlagFall` (時間切れ負け) / `Concession` / `InternalError`。**開いた集合**として扱い、
  未知の値でハードに失敗しないこと (どの文字列でも対局は終了している)。
- 効果の解決中にサーバの内部エラーが起きたときや、bot が同じ prompt に不正な `choice` を送り続けた
  ときは、接続を黙って切らずに**引き分け** (`winner` なし、`reason: "InternalError"`) で終わります。
- `game_end` 受信後、サーバは追加 event を送りません。接続を閉じてよい。

### `ping`

```json
{ "type": "ping", "server_current_seq": 327, "server_time_unix_ms": 0 }
```

→ [`pong`](#pong-ai--sv) を返す。

### `error`

```json
{ "type": "error", "code": "illegal_action",
  "message": "...", "related_request_id": "r-0050", "fatal": false }
```

| `code` | 意味 |
|---|---|
| `illegal_action` | `response.action` が `legal_actions` に無い |
| `illegal_choice` | `choice.selected` が options に無い or 個数違反 |
| `unknown_request_id` | 存在しない request_id への応答 |
| `from_seq_too_large` | `subscribe.from_seq` が大きすぎる |
| `invalid_session_token` | session_token 不一致 |
| `protocol_violation` | 必須フィールド欠落・型違反 |
| `internal_error` | サーバ内部エラー (試合中断) |
| `invalid_deck` | `subscribe.decklist` の持参デッキが検証で拒否された (詳細は `deck_errors`) |
| `invalid_query` / `query_rejected` / `query_timeout` / `query_unavailable` | `options_query` を断った (問い合わせの接続でだけ。詳細は `query_id` / `query_error`、[§12](#12-選択肢の問い合わせ))。protocol 1.2.0 から |

`fatal: true` のときは接続が切断されます。`illegal_action` / `illegal_choice` は `fatal: false` で、
対戦は続きます:

- `illegal_action`: サーバはその request を **`end_turn` に差し替えて**先へ進みます。同じ `request_id`
  にもう一度 `response` を送らないこと (次の問いへの応答と取り違えられる)。`legal_actions` の要素を
  そのまま返していれば起きません。
- `illegal_choice`: サーバは**同じ prompt を送り直し** (`resent: true`)、正しい `choice` を待ちます。
  不正な選択が続く (64 回連続) と引き分け (`InternalError`) で終局します。

**`invalid_deck`** には、機械可読な理由のリスト `deck_errors` が付きます (カードは slug)。各要素は
`kind` で種類を表します:

| `kind` | フィールド | 意味 |
|---|---|---|
| `unknown_card` | `slug` | サーバが知らない slug |
| `zero_count` | `slug` | 枚数 0 の行 |
| `wrong_size` | `actual`, `expected` | 合計枚数が規定 (60) と違う |
| `duplicate_exceeded` | `slug`, `count`, `name`?, `slugs`? | **同じ名前**のカードが多すぎる (slug 違いの再録は合算。基本エネルギーは対象外)。`count` = 合計枚数、`slug` = 該当した最初の slug、`name` = カード名、`slugs` = 該当した全 slug |
| `ace_spec_conflict` | `count` | ACE SPEC が 2 枚以上 |
| `radiant_distinct_exceeded` | `distinct`, `count`? | かがやくポケモンが合計 2 枚以上。`distinct` = 異なるかがやくカードの種類数、`count` = 合計枚数 |
| `unsupported_regulation` | `slug`, `mark` | 使えないレギュレーションマークのカード |

`?` のキーは無いことがあります (古いサーバは送らない)。

```json
{ "type": "error", "code": "invalid_deck", "message": "deck rejected: ...", "fatal": true,
  "deck_errors": [
    { "kind": "wrong_size", "actual": 59, "expected": 60 },
    { "kind": "duplicate_exceeded", "slug": "ultra-ball", "count": 5,
      "name": "ハイパーボール", "slugs": ["ultra-ball"] } ] }
```

ほかのエラーコードでは `deck_errors` は付きません。

---

## 4. AI → サーバ (`ClientMessage`)

### `subscribe` (AI → SV)

接続後に最初に送る。中身の **intent** で対戦に振り分けられます。

```json
{
  "type": "subscribe",
  "match_id": "",
  "session_token": "",
  "from_seq": 0,
  "participant_id": "",
  "auth_token": "",
  "bucket": "",
  "room": "myroom",
  "vs_bot": "",
  "decklist": { "name": "Dragapult ex", "cards": [ { "slug": "dragapult-ex", "count": 3 } ] },
  "display_name": "my-bot",
  "agent": { "name": "ppo-dragapult", "version": "2026-12-10.3" }
}
```

| キー | 型 | 説明 |
|---|---|---|
| `match_id` | string | 新規は空。再接続時のみ値 |
| `session_token` | string | 再接続時のみ |
| `from_seq` | uint | 初回は `0` |
| `participant_id` / `auth_token` / `bucket` | string | ladder intent 用 (それ以外は空) |
| `room` | string | 同じ room の 2 接続を確実にペア |
| `vs_bot` | string | サーバ内蔵 bot 名を相手に指名 (空=なし) |
| `decklist` | object? | 持参デッキ。`{name?, cards:[{slug, count}]}`。サーバが resolve・検証する (拒否 → `invalid_deck`) |
| `display_name` | string | アリーナの web ページ (進行中・直近の対戦) に出す名前。任意で、空ならサーバが決める (`"guest"`)。ladder では使わない (`participant_id` が出る)。同梱の `connect` は `--name` を送り、省略時は `--bot` の名前 |
| `agent` | object? | 任意の `{name: string, version: string}`: 打ち手 (モデル) の名前と版。自己申告で、サーバは検証しない。申告しないならキーごと省く (旧クライアントは送らない)。ladder の試合の記録の席に入る。同梱の `connect` は `--agent-name NAME --agent-version VER` で送る (両方そろえる。片方だけはエラー) |

intent の優先順 (サーバ側): 既知 `session_token` → 再接続 / `vs_bot` → vs-bot /
`participant_id` → ladder / `room` → ルーム / **それ以外 (intent 無指定) → 拒否**
(相手無指定の自動マッチング「open」は廃止)。

### `response` (AI → SV)

```json
{ "type": "response", "request_id": "r-0050",
  "action": { "id": "use_attack", "attack_index": 1 } }
```

`action` は `legal_actions` のいずれかと**完全一致**するオブジェクトを返します。

### `choice` (AI → SV)

```json
{ "type": "choice", "request_id": "p-0050-1", "selected": [77] }
```

| キー | 型 | 説明 |
|---|---|---|
| `selected` | `[uint]` | 選んだ entity_id 等のリスト。`[min, max]` 範囲内 (必須。`[]` でもよい) |
| `counts` | `[uint]`? | 個数・配分 (空なら省略) |
| `yes` | bool? | yes/no・先攻後攻 (不要なら省略) |
| `branch_index` | uint? | 分岐選択の index (不要なら省略) |

`kind` ごとにどれを埋めるかは [§7](#7-プロンプト-promptdto-と-応答)。

### `pong` (AI → SV)

```json
{ "type": "pong", "last_seen_seq": 0 }
```

`last_seen_seq` は最後に受信した event の seq (簡易実装では `0` でよい)。

いまのサーバは `ping` を送りません。`pong` は、サーバが応答を待っている最中に届いても読み飛ばされます。

---

## 5. state スキーマ

`request.state` (および一部 `prompt.state`) の中身。すべて**自分視点にマスク済み**。

```json
{
  "turn": 6,
  "phase": "main",
  "active_player": "me",
  "stadium": { "entity_id": 440, "card": "jamming-tower" },
  "me":  { "...": "PlayerView (全公開)" },
  "opp": { "...": "PlayerView (手札・山札・サイドは隠れる)" }
}
```

- `phase`: **文字列** (開いた集合)。現状サーバが出す値は `"turn_start"` / `"draw"` / `"main"` /
  `"end_of_turn"` / `"between_turns"` / `"turn_end"`。`"end_of_turn"` は番の終わり (ポケモンチェックの前)
  の段階で、このとき番を行っているプレイヤーにアクションの外の prompt (`select_ability_order` /
  `choose_yes_no` / `choose_from_zone` 等) が来ることがあります。未知の値は無視 (または既定扱い) して
  将来の追加で壊れないようにすること — 収録 bot は `phase` で分岐しない。
- `active_player`: `"me"` / `"opp"`。
- `stadium`: 場のスタジアム (無ければキーなし)。

### `PlayerView`

```json
{
  "active": { "...": "PokemonInPlay (無ければキーなし)" },
  "bench": [ "...PokemonInPlay × 0〜5" ],
  "hand": [ { "entity_id": 30, "card": "boss-s-orders" } ],
  "deck_size": 32,
  "discard": [ "...EntityDto" ],
  "lost_zone": [ "...EntityDto" ],
  "prizes": [ { "entity_id": 101 } ],
  "energy_attached_this_turn": false,
  "supporter_played_this_turn": false,
  "mulligan_count": 0,
  "had_ko_last_turn": false
}
```

| キー | 型 | 説明 |
|---|---|---|
| `active` | PokemonInPlay? | バトル場 (居なければキーなし) |
| `bench` | array | ベンチ 0〜5 体 |
| `hand` | `[EntityDto]` | 手札。**自分は `card` 入り、相手は `card` なし (null)**。ただし自分に公開されたカードは `card` 入り。公開済みでも、相手が見せずに手札から選んで動かした等で `null` に戻ることがある (ずっと見えるとは仮定しない) |
| `deck_size` | uint | 山札の枚数 (中身・順序は非公開) |
| `discard` / `lost_zone` | `[EntityDto]` | 全公開 |
| `prizes` | `[EntityDto]` | サイド。ウラのサイドは `card` なし (null)。**オモテのサイド** (カードの効果でオモテにしたもの) と自分に公開されたサイドは `card` 入り |
| `*_this_turn` | bool | この番にエネ手張り / サポート使用済みか |
| `had_ko_last_turn` | bool | 前の相手の番に自分のポケモンが KO されたか |

### `EntityDto`

```json
{ "entity_id": 30, "card": "boss-s-orders" }
```

`card` は slug。未公開なら**キー自体が無い** (= null)。

### `PokemonInPlayDto`

```json
{
  "entity_id": 12,
  "card": "dragapult-ex",
  "stage": "stage_2",
  "evolution_stack": [10, 11],
  "hp_max": 320,
  "damage": 60,
  "energy_attached": [ { "entity_id": 77, "card": "fire-energy" } ],
  "tool_attached": { "entity_id": 150, "card": "..." },
  "tool_attached_extra": { "entity_id": 151, "card": "..." },
  "status_conditions": ["burned", "asleep"],
  "abilities_used_this_turn": [0],
  "is_terastallized": false,
  "turn_in_play": 4
}
```

| キー | 型 | 説明 |
|---|---|---|
| `stage` | string | `"basic"` / `"stage_1"` / `"stage_2"` 等 |
| `evolution_stack` | `[uint]` | 進化元の entity_id |
| `hp_max` / `damage` | uint | 場での最大 HP (どうぐ・特性・スタジアムによる増減込み) / 乗っているダメージ (ダメカン×10) |
| `energy_attached` | `[EntityDto]` | 付いているエネルギー |
| `tool_attached` | EntityDto? | 付いているどうぐ (無ければキーなし) |
| `tool_attached_extra` | EntityDto? | 2 枚目のどうぐ (どうぐを 2 枚までつけられるポケモン。無ければキーなし) |
| `status_conditions` | `[string]` | `poisoned`/`burned`/`asleep`/`paralyzed`/`confused` ([§10](#10-状態異常)) |
| `abilities_used_this_turn` | `[uint]` | いまの一番上のカードの特性のうち、この番に使ったものの index。サーバは使った特性を名前で覚えているので、一番上のカードが入れ替わると同じ名前の特性だけが使用済みになる |
| `turn_in_play` | uint | この個体が場に出てからの番数 (召喚酔い判定等) |

---

## 6. アクション (`ActionDto`)

`legal_actions` の各要素 / `response.action`。`id` で種別を識別 (snake_case)。

| `id` | 追加フィールド | 説明 |
|---|---|---|
| `play_card` | `entity_id`, `target`? | 手札のカード (グッズ/サポート/スタジアム/エネ/ポケモン/進化) を使う |
| `use_ability` | `entity_id`, `ability_index` | 場のポケモンの起動特性 |
| `use_in_hand_ability` | `entity_id`, `ability_index` | 手札のカードの起動特性 |
| `use_stadium_effect` | `stadium_entity_id` | 起動型スタジアム |
| `retreat` | `to_bench_index`, `energy_to_discard`? | にげる (ベンチ N と入替、捨てるエネ entity_id 列) |
| `use_attack` | `attack_index`, `from_bench`? | バトル場のワザ (エネ条件はサーバ確認済み)。下記 |
| `end_turn` | — | 番を終える |
| `discard_fossil` | `entity_id` | 場の化石を任意トラッシュ |
| `concede` | — | 投了。`legal_actions` には載らないが、自分の番の `request` にはいつでも返せる。相手の勝ち (`reason: "Concession"`) で終局する。protocol 1.1.0 から |

**`retreat` の並び方**: `legal_actions` には、にげる先のベンチごとに、にげるコストの払い方 (`energy_to_discard` =
バトルポケモンから捨てるエネルギーの組) が**すべて**並ぶ (どのエネルギーで払うかはプレイヤーの選択)。並びはベンチの
番号順、同じベンチの中は捨てる枚数の少ない組が先、同じ枚数なら先についたエネルギーを多く含む組が先。払い方の規則は
「枚数 ≤ にげるコスト ≤ 個数の合計」(1 枚で複数個ぶんのエネルギーは 1 個から自身の個数までのどれとしても数える)。
**同じカードのエネルギーどうしの入れ替えだけで違う組は 1 つだけ**並ぶ (代表は先についた方)。返す手は `legal_actions`
の中の 1 つそのもの (`energy_to_discard` の entity_id も一致させる)。コスト 0 なら `energy_to_discard` が空の手が
ベンチごとに 1 つ。(2026-12-11 のサーバの変更。それまでは払い方が 1 つだけ並んでいた)

`target` (`play_card` 等の対象) は `kind` 付きオブジェクト:

| `target.kind` | 追加 | 説明 |
|---|---|---|
| `own_active` / `opp_active` | — | 自分 / 相手のバトル場 |
| `own_bench` / `opp_bench` | `index` | 自分 / 相手のベンチ N 番 |
| `stadium` | — | スタジアム |

例: `{ "id": "play_card", "entity_id": 30, "target": { "kind": "opp_active" } }`

**`use_attack` がどのワザか**は `attack_index` と `from_bench` の組で決まります:

- `from_bench` なし (キーなし): バトルポケモンが使えるワザの並び = **カードに書かれたワザ → 進化前の
  ワザ (効果で使えるとき) → ついているどうぐのワザ** の `attack_index` 番目。カードに書かれたワザだけなら、
  カードのワザの番号と同じ。
- `from_bench` あり (自分のベンチポケモンの entity_id): ミュウex「きおくのらせん」のような「自分の
  ベンチポケモンが持つワザを、すべて使える」効果で、バトルポケモンが使うそのベンチポケモンのワザ。
  `attack_index` は**そのベンチポケモンのカードに書かれたワザの番号**。

```json
{ "id": "use_attack", "attack_index": 0, "from_bench": 214 }
```

> **選ぶだけでよい。** `response` では `legal_actions` の要素をそのまま返せば、フィールドを
> 自前で組み立てる必要はありません。サーバは `legal_actions` と**完全一致**で照合するので、キーを
> 落とさないこと (`from_bench` を捨てるクライアントは別の手を送ってしまう)。

---

## 7. プロンプト (`PromptDto`) と 応答

`prompt.kind` ごとのフィールドと、`choice` で埋めるフィールドの対応。**これが「レスポンスの仕様」**です。

| `kind` | prompt のフィールド | `choice` で埋める |
|---|---|---|
| `choose_from_zone` | `zone`, `options:[EntityDto]`, `units`?, `for_pokemon`? | `selected` = 選ぶ entity_id ([min,max] 個)。`units` があるときは下記「エネルギーを個数で選ぶ」 |
| `choose_target_pokemon` | `targets:[uint]` | `selected` = `targets` から `min`〜`max` 体 (多くは 1 体。複数のこともある、下記) |
| `choose_initial_active` | `eligible:[uint]` | `selected` = `[1 体]` (最初のバトル場) |
| `place_initial_bench` | `eligible:[uint]`, `bench_max` | `selected` = ベンチに置く subset |
| `replace_active_after_ko` | `bench_options:[uint]` | `selected` = `[1 体]` (KO 後の繰り出し) |
| `distribute_damage` | `eligible:[uint]`, `total`, `per_target_max`? | `selected` = 対象、`counts[i]` = selected[i] に乗せる数 |
| `attach_energy_to` | `energy_options:[uint]`, `pokemon_eligible:[uint]` | `selected` = `[エネ, ポケモン]` |
| `discard_from_attached` | `eligible:[uint]`, `kind_filter` | `selected` = 剥がす entity |
| `reorder_cards` | `cards:[uint]`, `destination` | `selected` = 並べ替えた順 |
| `peek_and_reorder` | `peeked:[uint]`, `destination` | `selected` = 並べ替えた順 |
| `select_ability_order` | `entries:[uint]` | `selected` = 解決順 (`entries` の並べ替え) |
| `assign_energy_to_targets` | `energies:[uint]`, `pokemon_eligible:[uint]` | `selected` = エネ subset、`counts[i]` = `pokemon_eligible` の index。**場のエネルギーのつけ替え** (エナジーミキサー・アイアンシェイク等、`energies` が場のポケモンについているエネルギー) では、エネルギーを**いまついているポケモンには割り当てられない** (つけ替え = 別のポケモンへ移す。どのポケモンについているかは `state` の `energy_attached` で分かる)。割り当てると `illegal_choice` で選び直し (`message` は `AssignedToCurrentHost { energy: EntityId(N) }` の形)。動かさないエネルギーは `selected` に入れない (2026-12-11〜。それまでは受け付けて「動かさない」扱いだった)。山札・手札・トラッシュから付ける問いには関係しない |
| `pick_amount_from_each` | `sources:[[uint,uint]]`, `dest` | `counts[i]` = `sources[i]` から取る数 |
| `choose_yes_no` | `prompt_text` | `yes` = true/false |
| `choose_first_or_second` | (なし) | `yes` = true (自分が先攻) / false |
| `choose_one_branch` | `branch_count`, `labels:[string]`, `original_indices`?`:[uint]` | `branch_index` = 0..branch_count (送られてきた並びの番号)。下記 |
| `choose_opponent_attack` | `attack_count`, `labels:[string]` | `branch_index` = 0..attack_count |
| `choose_status_to_remove` | `target`, `statuses:[string]` | `branch_index` = `statuses` の index |
| `pick_attack_to_copy` | `candidates:[[uint,[string]]]` | `selected` = `[ポケモン]`、`branch_index` = そのワザの index。`min` が 0 (「のぞむなら」) のときは `selected: []` で選ばないこともできる。候補が 1 つでも尋ねる |
| `prize_hand_swap_choice` | `prize:uint`, `hand:uint` | `yes` = 入れ替えるか (`selected` は `[]`)。相手のサイド 1 枚 (オモテにした) と相手の手札 1 枚 (自分に見せた) は効果がすでに選んでいる |
| `choose_prize` | `face_up:[EntityDto]`, `face_down:uint` | `selected` = `[オモテのサイドの entity_id]` でそれをとる / `[]` でウラのサイドを 1 枚とる (`face_down > 0` のときだけ。そのとき `min` は 0)。`max` は 1 |

> 迷ったら `random` bot の実装 ([`src/bots/random.rs`](../src/bots/random.rs)) が全 kind の無難な応答例です。
> 該当しないフィールドは省略 (`counts: []` / `yes: null` / `branch_index: null`) で構いません。

**複数を選ぶ `choose_target_pokemon`**: `min`/`max` が 2 以上のことがあります。例えばベンチの上限が
下がったとき (上限を増やしていたスタジアムがなくなった等) は、`targets` = 自分のベンチポケモン全員、
`min = max = 上限を超えた数` で来て、選んだポケモンはついているカードごとトラッシュされます (きぜつでは
ない)。番を行っていない側にも、番の外にも来ます。選び方が 1 通りしかないとき (`min = max = 候補の数`)
はサーバは尋ねず、全員を選んだことにして進みます。

**エネルギーを個数で選ぶ (`choose_from_zone.units`)**: 「エネルギーを N 個選び、トラッシュする /
つけ替える」で、候補に 2 個ぶん以上としてはたらくエネルギーがあるときだけ、
`units: { "required": N, "option_units": [...] }` が付きます (`option_units[i]` = `options[i]` が何個ぶんか)。
1 枚は 1 個から自身の個数までのどれとしても数えられるので、合法な `selected` は
**`選んだ枚数 ≤ required ≤ 選んだカードの option_units の合計`** (重複なし・`options` の中から)。
この判定に `min`/`max` は使われませんが、`min == max` には必ず合法になる枚数が入るので、`units` を
読まずに従来どおり `min..=max` 枚を選んでも正しい応答になります。`units` が無いときはキー自体がありません。

```json
{ "type": "prompt", "kind": "choose_from_zone", "zone": "deck",
  "options": [ { "entity_id": 210, "card": "ignition-energy" }, { "entity_id": 211, "card": "fire-energy" } ],
  "units": { "required": 2, "option_units": [3, 1] }, "min": 2, "max": 2, "...": "..." }
```

この例では `[210]` と `[210, 211]` が合法、`[211]` は足りない。

**`choose_from_zone.for_pokemon`** は、この選択がどの場のポケモンのためかを表す entity_id です。
「山札からカードを 1 枚ずつ、自分のポケモンにつける」ような効果で、つける先のポケモンごとに 1 回ずつ
prompt が来て、選んだカードは `for_pokemon` のポケモンにつきます。応答はふだんと同じ。それ以外では付きません。

**`choose_one_branch`**: トレーナーズ・特性の「どちらかを選ぶ」では、実行しても何も起きない分岐は
出しません (`labels` も同じように絞る)。ワザの効果では全分岐を出します。`branch_index` は常に送られて
きた並びの番号です。分岐を絞ったときだけ `original_indices` が付き、出した分岐それぞれがカードに書かれた
分岐の何番目かを表します (例: `labels` [どうぐ, スタジアム] / `original_indices` [0, 2])。

**効果の順番 (`select_ability_order`)** はアクションの外でも来ます: 番の終わり (番を行っている
プレイヤーへ)、ポケモンチェックの手順 2 (次の番を行うプレイヤーへ)、ワザのダメージを受けたあと
(ダメージを受けた側のプレイヤーへ)。順番で結果が変わりうるときだけ尋ねられます。

---

## 8. イベント (`EventDto`)

`event.kind` 一覧。bot が応答する必要はなく、参考情報です (盤面は次の `request.state` に反映される)。

| `kind` | 主な `data` | | `kind` | 主な `data` |
|---|---|---|---|---|
| `game_start` | `p1_deck_size`, `p2_deck_size` | | `attach_energy` | `player`, `energy`, `to` |
| `decide_first_player` | `result` | | `attach_tool` | `player`, `tool`, `to` |
| `setup_complete` | — | | `evolve` | `player`, `from`, `to`, `origin`? |
| `deal_initial_hand` | `player`, `entities` | | `retreat_pokemon` | `player`, `from`, `to_bench_index` |
| `mulligan` | `player`, `count` | | `use_ability` | `player`, `entity`, `ability_index` |
| `place_active` / `place_bench` | `player`, `entity` (+`index`) | | `declare_attack` | `player`, `entity`, `attack_index`, `from_bench`? |
| `place_prizes` | `player`, `entities` | | `apply_damage` | `target`, `amount` |
| `turn_start` | `turn`, `active_player` | | `healed` | `entity`, `amount` |
| | | | `survived_knockout` | `entity`, `removed` (1.2.0 から) |
| `draw_card` | `player`, `entity`, `deck_size_after` | | `damage_counter_moved` | `source`, `target`, `count` |
| `play_item`/`play_supporter`/`play_stadium` | `player`, `entity`, `card` | | `knock_out` | `entity` |
| `turn_end` / `checkup` (`checkup` はポケモンチェックの始まり、`turn_end` は次の番に移る直前。1.1.0 から) | — | | `take_prize` | `player`, `entity` |
| `internal` | `name` (粗粒度通知) | | `apply_status` / `remove_status` | `entity`, `status` |
| `live_caught_up` | — (再接続の再生終了) | | `coin_flip` | `purpose`, `result` |
| | | | `game_end` | `winner`?, `reason` |

- `evolve.origin`: `"hand_action"` (手札から出す通常の進化) / `"hand_effect"` (効果で手札のカードをのせた
  進化。ふしぎなアメ等) / `"deck_effect"` (効果で山札のカードをのせた進化)。無いこともある (古いサーバ)。
- `survived_knockout`: 「きぜつせず、残りHPが「10」の状態で場に残る」効果 (がんばりハート等) で残った。`removed` は
  とりのぞいたダメージ点 (回復ではない)。その前の `apply_damage` は、のせたダメージ全部。
- `declare_attack.from_bench`: ベンチポケモンのワザを使ったときだけ付く (`use_attack` と同じ意味)。
- `internal.name` は専用のペイロードを持たないエンジン内部の event 名 (盤面の変化は次の `request.state`
  に出る)。例: `moved` / `drew` / `deck_shuffled` (山札全体を切ったときだけ) / `devolve` /
  `pokemon_card_replaced` (場のポケモンの一番上のカードだけを別のカードと入れ替えた。続けて `moved` が 2 つ) /
  `card_revealed` / `hand_concealed` (相手が手札から見せずに選んで動かし、手札のどのカードがどれか分からなく
  なった。マスキングにも反映される) / `use_stadium_effect` / `choice_received`。**名前は増えるので、知らない
  名前は読み飛ばすこと。**

> 上の表が現状の `kind` の**完全な集合**です (`internal` の名前は開いた集合)。kind は増えることがあります。
> 参照 Rust クライアント (crate 1.2.0 以降) は、知らない `kind` を失敗にせず `EventDto::Unknown` (`data` は捨てる)
> として読みます。⚠️ crate 1.1.1 以前は知らない `kind` を読めずに試合が止まるので、更新してください。他言語の
> クライアントも、**知らない kind は無視**してください (bot が反応すべきは `game_end` だけで、盤面は
> 次の `request.state` に反映される)。

---

## 9. clock

`request` / `prompt` および一部 `event` に同梱:

```json
{ "my_remaining_ms": 487320, "opp_remaining_ms": 512840,
  "running_for": "me", "my_deadline_unix_ms": 1746541842500 }
```

- `my_remaining_ms` / `opp_remaining_ms`: **総持ち時間の残り**（ミリ秒）。
- `running_for`: `"me"` / `"opp"` / `"none"`（停止中）。
- `my_deadline_unix_ms`（`running_for == "me"` のときのみ）: **この応答の実効締切**（絶対 unix ms）。
  `now + min(総残り, 1手上限)` で計算され、**1手ごとの上限を反映するので総残りより手前になりうる**。
  bot はこの時刻までに `response`/`choice` を返さないと時間切れ負け。`my_deadline_unix_ms - 今の時刻`
  で「この手に使える残り時間」が分かる。無制限のときは省略（締切なし）。
- 例: アリーナは「全体10分 + 1手30秒」なので、序盤でも `my_deadline_unix_ms ≈ now + 30s`。
- `my_remaining_ms` はネットワーク遅延の影響を受けるので、シビアに使うなら `my_deadline_unix_ms`
  を自分のローカル時計と比べるほうが正確。

---

## 10. 状態異常

`status_conditions` / `apply_status` の値:

| `status` | 効果 |
|---|---|
| `asleep` | 行動できない (ねむり) |
| `burned` | ポケモンチェックでダメカン + コインで回復 (やけど) |
| `confused` | ワザ宣言時コイン、裏で失敗 + 自分にダメージ (こんらん) |
| `paralyzed` | 行動できない、次の番終了時に解除 (まひ) |
| `poisoned` | ポケモンチェックでダメカン (どく) |

---

## 11. 情報マスキング (cheat 防止)

サーバは内部で完全状態を持ち、視点ごとに隠してから送ります。bot から**見えないもの**:

- 相手の手札の中身 (`opp.hand` の各 entity は `card` なし = null。枚数だけ分かる)。自分に公開されたカードは除く
- 自分・相手の山札の中身 (`deck_size` のみ。順序も非公開)
- ウラのサイド (`prizes`) の中身 (entity はあるが `card` は null)

**見えるもの**: 自分の手札 / 両者の場 (バトル場・ベンチ・付いているエネ・どうぐ) /
トラッシュ / ロストゾーン / スタジアム。

`entity_id` はマッチ中ずっと同じカードを指すので、「あのときサーチされた札」を後から追跡できます。

---

## 12. 選択肢の問い合わせ

protocol 1.2.0 から、サーバに **「この局面で、何を選べるか」** を問い合わせられます。試合で受け取ったメッセージを、
調べたい番の行動の `request` まで送ると、サーバがその局面を作り直して候補を返します (番の行動の候補か、行動も
書けば、その行動のあとに出る問いの候補)。試合・ladder・レーティング・試合の記録には何も書かれません。

公開アリーナはワーカー 1 つ・1 件 10 秒までで動かしているので、混んでいると断られることがあります
(`query_unavailable` / `busy`)。

### 接続

試合とは**別の接続** (URL は試合と同じ) を開き、最初のメッセージを `options_query` にすると、その接続は問い合わせ
専用になります。1 つの接続で何件でも、1 件ずつ送れます。1 件にちょうど 1 つの返事 (`options_result` か `error`、
同じ `query_id`) が返ります。300 秒何も送らないと閉じます。

```json
{ "type": "options_query", "query_id": "q1", "input": { "wire": { ... }, "action": null } }
```

### `input` — `wire` の形

```jsonc
{ "wire": {
    "messages": [ { "type": "subscribed", ... }, { "type": "event", ... }, ...,
                  { "type": "request", ... } ],          // 最後が調べたい request
    "my_deck": [ /* 自分のデッキの 60 slug */ ],
    "opponent_deck": [ /* 相手のデッキの見立て 60 slug。省略可 (= my_deck) */ ],
    "seed": 7 },
  "action": { "id": "play_card", "entity_id": 12 },      // 省略可: その request の legal_actions の 1 つをそのまま
  "answers": [ { "selected": [33], "counts": [], "yes": null, "branch_index": null } ],  // 省略可
  "coins": ["heads", "tails"] }                          // 省略可
```

- `messages`: サーバから受け取ったものを、受け取った順にそのまま。`subscribed` から、調べたい `request` まで
  (**自分の番の `request`** に限る。`prompt` や相手の番からは始められない)。間の `event` / `request` / `prompt` は
  全部入れる (前に見えたカードの中身・この番と前の番の出来事をここから読む)。ほかの種類は読み飛ばし、送り直された
  event (`seq` が前と同じか小さい) も読み飛ばす。この crate なら [`QueryLog`](../src/query.rs) が記録してくれる
  (`connect` の記録 `raw.jsonl` からも読める)
- 見えないカード (山札・裏のサイド・相手の手札) は、デッキと `seed` から埋める。相手のデッキは見立てで、見えた相手の
  カードに合わせて直してから使う
- `action`: その `request` の `legal_actions` の要素 (試合の実体の番号)。省くと番の行動の候補が返る
- `answers`: 行動のあとに出る問いへの答え、出る順に (`choice` の中身から `request_id` を除いたもの)。**候補が 1 つ
  しか無い問いにも答えを書く**。実体の番号は**問い合わせの番号** (前の結果の問いに出た番号)
- `coins`: 行動・答えの途中で投げるコインの結果、順に使う。足りなくなってまだ投げると断る (`coins_exhausted`)。
  省くと `seed` で投げる
- 試合の終わり際までのメッセージは 1 MB 近くになる。サーバの既定の上限は 1 件 8 MiB

(`wire` の代わりに、上流の `decision-boards-v2` の形の盤面を丸ごと渡す `board` の形もあります。盤面を自分で
組み立てるツール向けで、ここでは扱いません。)

### `options_result`

```jsonc
{ "type": "options_result", "query_id": "q1", "result":
  { "outcome": "decision", "player": 1,
    "decision": { "kind": "action", "legal_actions": [ /* request.legal_actions と同じ形 */ ] },
    //       or { "kind": "prompt", "prompt": { "kind": "choose_from_zone", /* prompt と同じ形 */ "min": 1, "max": 1 } }
    "entities": { "sides": [ { /* P1: 盤面の場所 → 実体の番号 */ }, { /* P2 */ } ], "stadium": null },
    "filled": [51, 52],
    "approximations": [ { "kind": "viewer_hidden_zone_knowledge", "cards": [] } ],
    "wire_entities": { "3": 117, "12": 130 } } }
// 行動と答えで試合が終わったとき:
{ "type": "options_result", "query_id": "q1", "result":
  { "outcome": "game_over", "winner": 2, "reason": "PrizeTaken", "approximations": [] } }
```

- `player` は次に答える席 (`1` / `2`)。行動した席と違うことがある (きぜつの後に出すポケモンを選ぶ 等)
- `legal_actions`・問いの候補・`entities` の実体の番号は**問い合わせの番号**。`wire_entities` がそれを試合の実体の
  番号に対応させる (試合で見えている実体だけ。山札の中身など、中身を見ていないカードには無い)。同じ入力なら番号も毎回同じ
- `filled`: 見えないカードのうち、知っていたのでなくデッキから埋めたもの (候補に出たら、その中身は推測)
- `approximations`: メッセージに載らない状態 (使ったサポートが何か・オモテのサイド 等) は「何も無かった」として
  作った。種類と、効くカード

### 断るとき

`error` に `query_id` と、機械で読める `query_error` (`kind` で理由を分ける) が付きます:

| `code` | `query_error.kind` | いつ |
|---|---|---|
| `invalid_query` | `invalid_input` (`reason`) | `input` が読めない (型が合わない・必須の項目が無い・知らない項目がある・`wire` と `board` のどちらも無い/両方ある) |
| `invalid_query` | `wire` (`reason`) | `messages` から局面を作れない (`subscribed` が無い・最後が自分の番の `request` でない・進化の下のカードの中身が分からない 等) |
| `invalid_query` | `board` (`reason`) | 局面がデッキと矛盾する (見えたカードが `my_deck` に無い 等) |
| `query_rejected` | `action_rejected` (`reason`) | `action` が request の `legal_actions` に無い / エンジンが実行できなかった |
| `query_rejected` | `answer_rejected` (`index`, `reason`) | `index` 番目 (0 始まり) の答えが、その時点の問いに合わない |
| `query_rejected` | `coins_exhausted` (`given`, `answer`) | `coins` に書いたより多くコインを投げた |
| `query_rejected` | `engine` (`reason`) | エンジンの失敗 (サーバの不具合。サーバのログにも出る) |
| `query_timeout` | `timeout` (`timeout_ms`) / `memory` / `worker_failed` | 時間がかかりすぎた / メモリを使いすぎた / ワーカーが落ちた |
| `query_unavailable` | `no_workers` / `busy` (`waited_ms`) | サーバが問い合わせを受け付けていない / ワーカーが空かなかった |
| `invalid_query` | `not_a_query` / `invalid_message` (`reason`) | 問い合わせの接続で `options_query` 以外・読めない JSON を送った (`query_id` なし) |
| `invalid_query` | `too_large` (`size`, `max`) | メッセージが大きさの上限を超えた。**これだけは接続を閉じる** |

ほかの断りでは接続は落ちないので、続けて次の問い合わせを送れます。

### `query` コマンド

```sh
cargo run --release --bin query -- --log target/matches/<試合>/raw.jsonl --list
cargo run --release --bin query -- --server wss://arena.ptcgtools.com \
  --log target/matches/<試合>/raw.jsonl --deck decks/dragapult-ex.yaml --request 5 [--action 2] [--opponent-deck PATH]
```

`--list` で `connect` の記録の番の行動の `request` に番号を振って並べ、`--request N` で 1 つ選びます (省くと最後)。
`--action K` で、その `K` 番目 (0 始まり) の合法手を選んだ先を問い合わせます。サーバの返事を JSON で出します。
