**English** | [日本語](README.ja.md)

# Wire JSON Schema and real samples

The **type list (JSON Schema)** and **real samples** of the JSON that the server and an AI exchange over WebSocket.
Both are generated from the server (rules engine) code and copied here unchanged — **do not edit by hand**.
The human-readable protocol reference is [`../protocol.md`](../protocol.md).

| Path | Contents |
|---|---|
| `server-message.schema.json` | Server → AI `ServerMessage` (JSON Schema draft 2020-12). The shape the server **sends** (keys that may be omitted are not `required`) |
| `client-message.schema.json` | AI → server `ClientMessage`. The shape the server **accepts** (keys with defaults may be omitted) |
| `samples/server/<type>/…/NNN.json` | `ServerMessage`s actually received by a seat (after the per-viewer masking) |
| `samples/client/<type>/…/NNN.json` | `ClientMessage`s actually sent by a seat |
| `samples/index.json` | Which scene each sample comes from (scenario, decks, seat, game number, game_turn) |

Layout of `samples/`:

- `server/event/<kind>/` (`internal` is split by name: `server/event/internal/<name>/`), `server/prompt/<kind>/`,
  `server/error/<code>/`, `server/subscribed/`, `server/request/`
- `client/subscribe/<intent>/` (`room` / `vs_bot` / `ladder` / `reconnect`), `client/response/<action id>/`,
  `client/choice/<kind of the prompt answered>/`
- Up to 3 samples per kind (`001.json` …). Marked samples, one each: `resent-001.json` (a request / prompt with
  `resent: true`), `replayed-001.json` (an event replayed after reconnecting), `invalid-001.json` (an intentionally illegal choice)

Each sample body is the wire JSON itself (only pretty-printed). Time values (`timestamp_unix_ms` / `my_deadline_unix_ms` /
`server_time_unix_ms`) are replaced with fixed values so the files are reproducible, and `session_token` / `auth_token` are dummy values.

The samples come from real games played on the server with fixed decks, bots and seeds, plus scenes that rarely happen in
games (a rejected deck, an illegal action / choice, reconnecting) produced through the same server code paths.

Kinds that have no sample because the current server never sends them: `ping`, the error codes `unknown_request_id` /
`from_seq_too_large` / `invalid_session_token` / `internal_error`, the events `turn_end` / `checkup`, and the prompts
`attach_energy_to` / `discard_from_attached` / `reorder_cards`. They stay in the schema (the types exist), but a client does not
need to expect them today.

`tests/wire_samples.rs` checks that every sample deserializes into this client's types and serializes back to the same JSON.
