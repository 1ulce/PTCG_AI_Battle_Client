[English](README.md) | **日本語**

# wire の JSON Schema と実物の見本

サーバと AI が WebSocket で交わす JSON の **型の一覧 (JSON Schema)** と **実物の見本**です。どちらもサーバ
(ルールエンジン) のコードから自動で作ったものを、そのまま写しています。**手で編集しないでください。**
人が読むためのプロトコルの説明は [`../protocol.ja.md`](../protocol.ja.md) です。

| パス | 中身 |
|---|---|
| `server-message.schema.json` | サーバ → AI の `ServerMessage` (JSON Schema draft 2020-12)。サーバが**送る**形 (省略されうるキーは `required` に入らない) |
| `client-message.schema.json` | AI → サーバの `ClientMessage`。サーバが**受け取れる**形 (既定値のあるキーは省いてよい) |
| `samples/server/<type>/…/NNN.json` | 席に実際に届いた `ServerMessage` (視点ごとに隠した後) |
| `samples/client/<type>/…/NNN.json` | 席が実際に送った `ClientMessage` |
| `samples/index.json` | 各見本がどの場面のものか (場面・デッキ・席・何試合目か・game_turn) |

`samples/` の分け方:

- `server/event/<kind>/` (`internal` は名前ごとに `server/event/internal/<name>/`)、`server/prompt/<kind>/`、
  `server/error/<code>/`、`server/subscribed/`、`server/request/`
- `client/subscribe/<intent>/` (`room` / `vs_bot` / `ladder` / `reconnect`)、`client/response/<action の id>/`、
  `client/choice/<答えた prompt の kind>/`
- 1 つの種類につき 3 件まで (`001.json` …)。印つきは 1 件ずつ: `resent-001.json` (`resent: true` の request / prompt)、
  `replayed-001.json` (再接続で再生された event)、`invalid-001.json` (わざと不正にした choice)

見本の本体は wire の JSON そのもの (整形しただけ) です。時刻の値 (`timestamp_unix_ms` / `my_deadline_unix_ms` /
`server_time_unix_ms`) は、作り直しても同じファイルになるよう固定値に置き換え、`session_token` / `auth_token` はダミーの値にしています。

見本は、固定のデッキ・bot・種でサーバ上で実際に回した試合と、試合では出にくい場面 (デッキの拒否、不正な行動・選択、
再接続) をサーバと同じ経路で起こしたものから取っています。

今のサーバが送らないため見本が無い種類: `ping`、エラーの `unknown_request_id` / `from_seq_too_large` /
`invalid_session_token` / `internal_error`、event の `turn_end` / `checkup`、prompt の `attach_energy_to` /
`discard_from_attached` / `reorder_cards`。型はあるので schema には残っていますが、今のところクライアントが待ち受ける必要はありません。

`tests/wire_samples.rs` が、全見本をこのクライアントの型で読めて、書き戻すと同じ JSON になることを確かめます。
