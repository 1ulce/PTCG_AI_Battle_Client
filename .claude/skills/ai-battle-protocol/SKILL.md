---
name: ai-battle-protocol
description: PTCG_AI_Battle_Client (engine 非依存の外部 bot クライアント) で wire プロトコル / connect / BotPolicy を扱うときのリファレンス。サーバと交わす JSON (ServerMessage / ClientMessage / RequestMsg / PromptMsg / EventDto / Action / StateDto) のキー・型・serde tag を知りたいとき、`connect` の intent (room / vs-bot / ladder、open は廃止) や起動フラグを確認するとき、視点マスキング (相手の手札・山札・サイドが隠れる) の前提を知るとき、再接続 (session_token / from_seq / live_caught_up) や clock (時間制御) の wire 形を見るとき、prompt 種別ごとの choice 応答 (selected / counts / yes / branch_index) の埋め方を知りたいとき、wire DTO のフィールドを追加・変更して上流とのバイト一致を保つとき、新 bot を足すときに参照する。「プロトコル」「wire」「ServerMessage」「ClientMessage」「connect」「WebSocket」「intent」「マスキング」「protocol-wire」「上流同期」のキーワードで invoke。詳細な JSON 例は docs/protocol.md(.ja) を一次資料とする。
metadata:
  type: reference
---

# AI 対戦プロトコル / connect / 外部クライアント リファレンス (Client 側)

このリポ **PTCG_AI_Battle_Client** は、上流 [PTCG AI Battle Platform](https://github.com/shun-1ulce/PTCG_AI_Battle_Platform)
の対戦サーバに WebSocket で繋ぐ **engine 非依存の外部 bot クライアント**。
ルール審判・盤面マスク・マッチングはサーバ側。本リポは `BotPolicy` (自分の番に何をするか) と
`connect` クライアントだけを持つ。設計背景・全体像は `CLAUDE.md` を参照。

> **wire 形の一次ソースは [`src/wire/`](../../../src/wire/) の serde DTO。**
> 人間可読な JSON レベル仕様は [`docs/protocol.md`](../../../docs/protocol.md) (英語が正本) /
> [`docs/protocol.ja.md`](../../../docs/protocol.ja.md) (日本語ミラー)。
> 互換は [`tests/wire_contract.rs`](../../../tests/wire_contract.rs) で固定。
> **詳細なキー・型・全 prompt の choice 応答表・event 一覧・error コードは docs/protocol.md を見る。**

## 関連リソース

| ファイル | 用途 |
|---|---|
| `docs/protocol.md` / `docs/protocol.ja.md` | JSON レベルの正本リファレンス (英語が正、日本語はミラー) |
| `src/wire/protocol.rs` | `ServerMessage` / `ClientMessage` / `SubscribeMsg` / `RequestMsg` / `PromptMsg` (各 `PromptDto`) / `Choice` / `Error` |
| `src/wire/state.rs` | `StateDto` / `PlayerView` / `PokemonInPlayDto` / `EntityDto` |
| `src/wire/action.rs` | `Action` (= ActionDto, `tag=id`) / `ActionTarget` (`tag=kind`) / `EntityId` |
| `src/wire/event.rs` | `EventDto` (受信用、ループが分岐するのは `GameEnd` のみ) |
| `src/transport.rs` | `WsClient`: tungstenite 直叩きの WebSocket クライアント |
| `src/bin/connect.rs` | subscribe → Request/Prompt 応答ループ + 棋譜ログ (`target/matches/`) |
| `src/bots/mod.rs` | `BotPolicy` trait / `available()` / `build()` / 盤面読みヘルパー / `testutil` |
| `tests/wire_contract.rs` | サーバが送る JSON をデシリアライズできる契約テスト |

## メッセージの全体像

```
Bot                                    Server (上流 serve)
 │  subscribe {intent, decklist}  ───▶ │  intent で対戦に振り分け
 │  ◀─── subscribed {your_player, ...}  │
 │  ◀─── event {seq, kind, data}  ──── (両 AI へブロードキャスト、seq 順)
 │  ◀─── request {state, legal_actions} │  能動アクションを要求
 │  response {action}  ──────────────▶ │
 │  ◀─── prompt {kind, ...}             │  解決中の選択を要求
 │  choice {selected, counts, yes, ...} ─▶
 │  ◀─── ping / error                   │
 │  ◀─── event {kind: "game_end"}  ──── 終局
```

- **2 系統**: event ストリーム (seq 単調増加・欠番なし、ブロードキャスト) + request/prompt → response/choice (同期判断)。
- 全メッセージは `type` で識別 (`tag = "type", rename_all = "snake_case"`)。
- 1 WebSocket テキストフレーム = 1 JSON。エンドポイント `/ai-battle/v1/connect`。
- **サブプロトコルヘッダ `ptcgl-ai-battle.v1` (`Sec-WebSocket-Protocol`) は送らない** (上流 serve は negotiate しない → ハンドシェイク失敗)。

## connect — intent (接続ごとにいずれか必須)

```powershell
cargo run --release --bin connect -- --server wss://arena.ptcgtools.com `
  --room r1 --bot dragapult-takeuchi --deck decks/dragapult-ex.yaml --games 5
```

| intent | フラグ | 振り分け |
|---|---|---|
| room | `--room ID` | 同じ room の 2 接続を確実にペア |
| vs-bot | `--vs NAME` | サーバ内蔵 bot と即対戦 |
| ladder | `--participant-id ID --auth-token TOK [--bucket B]` | 認証 → matchmaker (要 ladder サーバ) |
| 再接続 | (既知 `session_token`) | 既存対戦へ経路付け |

- **intent 無指定はサーバが拒否する** (open = 相手無指定の先着ペアは 2026-06 廃止)。`connect.rs::run()` のガードでも事前に弾く。
- 各接続が `--deck` (BYO) を持参すれば**非対称デッキ**で対戦できる。持参デッキが検証で拒否されると `error{code:"invalid_deck", deck_errors:[...]}` (fatal) が来る。
- `--name NAME` で web に出す表示名 (`subscribe.display_name`、省略時は `--bot` の名前)。
- 公開アリーナは `wss://arena.ptcgtools.com` (TLS は前段で終端。平文ポートは一般に開いていない)。
- ループ: 接続 → `subscribe` 送信 → recv 分岐 (`Request`→`choose_action`→`Response` / `Prompt`→`choose_prompt`→`Choice` / `Event` は `game_end` で break / `Ping`→`Pong`)。`ChaCha20Rng` シード固定で決定的。
- 棋譜は常時 `target/matches/<UTC日時>-<bot>-vs-<相手>-seed<N>/` に保存 (`--log-dir` で変更)。`match.log`=人間可読 / `raw.jsonl`=送受信の完全 JSON。

## 視点マスキング (cheat 防止) — bot が見えるもの

サーバが god view を視点ごとに縮約して送る。bot 側に隠す情報は物理的に届かない。

- **隠れる**: 相手の手札の中身 (`card: null`、枚数のみ。自分に公開されたカードは名前入りだが、あとで null に戻ることがある) / 両者の山札 (`deck_size` のみ) / ウラのサイドの中身 (オモテのサイドは名前入り)。
- **見える**: 自分の手札 / 両者の場 (active/bench/付着エネ・どうぐ) / トラッシュ / ロストゾーン / スタジアム。
- `actor` (`"me"`/`"opp"`/`"system"`) は受信者視点。`entity_id` はマッチ中、同一カードを指し続ける。
- カード固有の数値 (HP/ワザ等) は state には乗らない → `CardFacts` (`is_ex` / `attack_index`) で pokemon-card-data から引く。

## 再接続 / clock (要点)

- 再接続: `subscribe{session_token, from_seq}` → サーバが `from_seq` 以降を `replayed:true` で再生 → `live_caught_up` meta event → pending な request/prompt を `resent:true` で再送。**時計は切断中も止まらない**。
- clock (`ClockSnapshot`): `request`/`prompt`/一部 event に同梱。`my_remaining_ms`=総持ち時間の残り、`running_for`=`me`/`opp`/`none`、`my_deadline_unix_ms`=この応答の実効締切。`correspondence` は無制限 (self-play 既定)。

## wire DTO を変更するときの規律 (上流とのバイト一致)

`src/wire/*` の serde 形は上流 `crates/engine-runtime/` `crates/engine-core/` を**真値とした片方向同期**。
1 バイトでもずれると通信が壊れる。

- フィールド名・`tag`/`content`/`rename_all`・`#[serde(default, skip_serializing_if=...)]`・`flatten` は契約。既存フィールドの**名前・型・tag を変えない**。追加は後方互換 (`#[serde(default)]`) で。
- `entity_id` / `card_id` は `u32` newtype だが serde 上は**素の数値**。文字列化しない (`"e-217"` ではなく `217`)。
- 変更したら `tests/wire_contract.rs` と `docs/protocol.md`(.ja) の**両方**を更新。戦略・DTO の変更は原則**上流で行ってここへ同期**する (このリポで独自改変しない)。

## bot の足し方 (詳細は CLAUDE.md)

1. `src/bots/<name>.rs` に `BotPolicy` 実装 struct を書く (`choose_action` / `choose_prompt`、迷ったら `RandomPolicy` 委譲)。
2. `src/bots/mod.rs` の `available()` / `build()` に登録。
3. `#[cfg(test)]` + `testutil` でテスト。
- 乱数は引数の `ChaCha20Rng` のみ (`Instant`/`SystemTime`/`thread_rng` 禁止 = 再現性を壊す)。
- 合法手から選ぶ。不明な局面で手を発明しない (`RandomPolicy` / `EndTurn` に倒す)。

## よくある罠

- **サブプロトコルヘッダを送る** → ハンドシェイク失敗。送らない。
- **intent を付け忘れる** → サーバ拒否。`--room` / `--vs` / `--participant-id`(+`--auth-token`) のいずれか必須。
- **entity_id を文字列で送る** → デシリアライズ失敗。数値で。
- **`action` を自前で組み立てて legal_actions と非一致** → `illegal_action` (サーバはその場で `end_turn` に差し替えて進む。同じ request_id に再応答しない)。legal_actions の要素を**そのまま返す** (`use_attack.from_bench` 等のキーを落とさない)。
- **`illegal_choice` の直後に自分から応答し直す** → 余分な choice が次の prompt に混ざる。サーバが同じ prompt を `resent:true` で送り直すので、それに答える (connect は `RandomPolicy` で答える)。
- **prompt は自分の番の自分のアクションの後にだけ来ると思う** → 相手の番・番の外にも来る (`choose_prize` / ベンチ超過トラッシュの `choose_target_pokemon` (min=max=超過数) / 効果の順番の `select_ability_order` 等)。`min`/`max` を守る。
- **上流が event kind / prompt kind を足したのに `src/wire` を同期しない** → `EventDto` / `PromptDto` は閉じた enum なので、未知の kind を受けた時点で `recv` が失敗して対戦を抜ける。
- **`game_end.reason` を snake_case と決め打ち** → 実値は `PrizeTaken` 等の PascalCase。`winner=None` は引き分け ("Draw")。
- **wire DTO を片方のリポだけ変更** → 通信不能。上流 + docs/protocol.md(.ja) + wire_contract を揃える。
- **event を全種ハンドルしようとする** → 不要。bot が分岐するのは `game_end` のみ、他は次の request.state に反映。
