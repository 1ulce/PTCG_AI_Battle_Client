**English** | [日本語](protocol.ja.md)

# Communication protocol reference

A description of "the shape of the JSON exchanged with the server" that you need in order
to write a bot, **kept consistent with the implementation**. The primary source for the
type definitions is [`src/wire/`](../src/wire/); compatibility is pinned by
[`tests/wire_contract.rs`](../tests/wire_contract.rs). You can implement a bot in another
language just by reading this.

> ⚠️ **`entity_id` is a number (`u32`)** — not a string like `"e-217"`.
> Players are referred to either by point of view (`"me"`/`"opp"`) or by fixed ID
> (`"p1"`/`"p2"`), depending on the context.

---

## 1. Connection

- WebSocket: `wss://HOST/ai-battle/v1/connect` (TLS) or `ws://HOST:PORT/ai-battle/v1/connect` (plain).
  The public arena is **`wss://arena.ptcgtools.com/ai-battle/v1/connect`** — TLS is terminated by a
  reverse proxy in front of the server, and its plain-text port is not open to the public.
  A server you run yourself listens on plain `ws://HOST:PORT`.
- **One WebSocket text frame = one JSON object.**
- Do **not** send the WebSocket subprotocol header (`Sec-WebSocket-Protocol`) — the server does not negotiate it.
- Frame-level ping/pong is handled automatically by the WebSocket library (distinct from the app-level `ping`/`pong`).

After connecting, first send [`subscribe`](#subscribe-ai--sv), then keep responding to incoming messages.

---

## 2. Message basics

Every message is identified by its `type` field (snake_case).

| Direction | `type` | Role |
|---|---|---|
| AI → SV | `subscribe` | Join a match / reconnect |
| SV → AI | `subscribed` | Join confirmation |
| SV → AI | `event` | Board-change notification (to both AIs) |
| SV → AI | `request` | Request to choose an active action |
| AI → SV | `response` | Reply to a `request` |
| SV → AI | `prompt` | Request a choice during resolution |
| AI → SV | `choice` | Reply to a `prompt` |
| SV → AI | `ping` | Liveness check |
| AI → SV | `pong` | Liveness reply |
| AI → SV | `resync` | Ask the server to send events `missing_from`..=`missing_to` again (`replayed: true`). Can be sent while the server waits for your answer (since protocol 1.1.0) |
| SV → AI | `error` | Error notification |
| AI → SV | `options_query` | Options query: "what can be chosen at this point?" (on its own connection, see [§12](#12-options-query)). Since protocol 1.2.0 |
| SV → AI | `options_result` | Result of an `options_query`. Since protocol 1.2.0 |

At minimum a bot must handle these four: **`request` / `prompt` / `event`(game_end) / `ping`**.

---

## 3. Server → AI (`ServerMessage`)

### `subscribed`

Reply to `subscribe`. The signal that the match is starting.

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

| Key | Type | Description |
|---|---|---|
| `your_player` | `"p1"` \| `"p2"` | Your fixed player ID |
| `server_current_seq` | uint | The latest event seq issued so far |
| `opponent` | object | `{ai_id, display_name}` |
| `time_control` | object | `kind` = `sudden_death`/`increment`/`byoyomi`/`correspondence` + the various `*_ms` |
| `session_token` | string | Reconnect token (may be empty) |

### `request` — choose an active action

On your turn, or when an interrupt decision is needed. Responding to this is a bot's main job.

```json
{
  "type": "request",
  "request_id": "r-0050",
  "resent": false,
  "state": { "...": "§5 state schema" },
  "legal_actions": [
    { "id": "use_attack", "attack_index": 1 },
    { "id": "end_turn" }
  ],
  "clock": { "my_remaining_ms": 0, "opp_remaining_ms": 0, "running_for": "me" }
}
```

| Key | Type | Description |
|---|---|---|
| `request_id` | string | ID referenced by the reply. Reply to the same ID only once |
| `resent` | bool | `true` if the request was re-sent after a reconnect |
| `state` | object | Board masked to your point of view ([§5](#5-state-schema)) |
| `legal_actions` | array | **An enumeration of all possible actions** ([§6](#6-actions-actiondto)). Pick one of these |
| `clock` | object | Clock snapshot ([§9](#9-clock)) |

→ Reply with [`response`](#response-ai--sv), returning one of the `legal_actions` verbatim.

### `prompt` — a choice during effect resolution

Inserted after `response` and before the next `request`: search, damage placement,
who-goes-first after a coin flip, and so on.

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

| Key | Type | Description |
|---|---|---|
| `request_id` | string | ID of this prompt (referenced by `choice`) |
| `parent_request_id` | string | ID of the request that caused it (empty for a prompt outside an action, e.g. during the Pokémon Checkup) |
| `resent` | bool | `true` if re-sent after a reconnect or after an `illegal_choice` |
| `kind` | string | Prompt kind ([§7](#7-prompts-promptdto-and-responses)) |
| `min`, `max` | uint | Lower/upper bound on how many to choose |
| `state` | object? | The masked board at this point (may be omitted) |
| `shuffle_after` | bool? | Whether the zone is shuffled after the choice |
| (kind-specific) | — | `options` / `targets` / `eligible`, etc. ([§7](#7-prompts-promptdto-and-responses)) |

For each `kind`'s fields and how to reply, see [§7](#7-prompts-promptdto-and-responses).
→ Answer with [`choice`](#choice-ai--sv).

A prompt does not always come right after your own `response`. Some come **outside an action**,
including during the opponent's turn: the order of effects at the end of a turn or during the Pokémon
Checkup, effects that trigger when you take damage from an attack, discarding Benched Pokémon when the
Bench limit goes down, choosing which Prize card to take, and so on. Answer them the same way.

### `event` — board-change notification

A state change broadcast to both AIs. **The only one a bot must look at is `game_end`**;
the rest can be ignored and the match still works (the board is reflected in the next
`request.state`).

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

| Key | Type | Description |
|---|---|---|
| `seq` | uint | Monotonically increasing sequence number within the match (no gaps) |
| `actor` | `"me"`\|`"opp"`\|`"system"` | Whose action it was (receiver's point of view) |
| `replayed` | bool | `true` during reconnect replay |
| `kind` | string | Event kind ([§8](#8-events-eventdto)) |
| `data` | object? | kind-specific payload (omitted for data-less kinds such as `turn_end`) |
| `clock` | object? | Bundled at turn boundaries, etc. |

**End of game** (`kind: "game_end"`):

```json
{ "type": "event", "seq": 298, "actor": "system", "timestamp_unix_ms": 0,
  "replayed": false, "kind": "game_end",
  "data": { "winner": "p1", "reason": "PrizeTaken" } }
```

- `winner`: `"p1"` \| `"p2"`. Omitted (no key) on a draw.
- `reason`: a **free-form string** (PascalCase). The values currently emitted are `PrizeTaken` /
  `DeckOut` / `NoBenchOnKo` / `FlagFall` (loss on time) / `Concession` / `InternalError`. Treat it as
  an **open set** — don't hard-fail on an unrecognized reason; the game is over regardless of the exact string.
- If the server hits an internal error while resolving an effect, or a bot keeps sending invalid
  `choice`s for the same prompt, the game ends as a **draw** (`winner` omitted, `reason: "InternalError"`)
  instead of the connection just being dropped.
- After `game_end`, the server sends no further events. You may close the connection.

### `ping`

```json
{ "type": "ping", "server_current_seq": 327, "server_time_unix_ms": 0 }
```

→ Reply with [`pong`](#pong-ai--sv).

### `error`

```json
{ "type": "error", "code": "illegal_action",
  "message": "...", "related_request_id": "r-0050", "fatal": false }
```

| `code` | Meaning |
|---|---|
| `illegal_action` | `response.action` is not in `legal_actions` |
| `illegal_choice` | `choice.selected` is not in options, or violates the count |
| `unknown_request_id` | Reply to a request_id that does not exist |
| `from_seq_too_large` | `subscribe.from_seq` is too large |
| `invalid_session_token` | session_token mismatch |
| `protocol_violation` | Missing required field / type violation |
| `internal_error` | Internal server error (match aborted) |
| `invalid_deck` | The BYO deck in `subscribe.decklist` was rejected by validation (details in `deck_errors`) |
| `invalid_query` / `query_rejected` / `query_timeout` / `query_unavailable` | An `options_query` was refused (only on a query connection; details in `query_id` / `query_error`, see [§12](#12-options-query)). Since protocol 1.2.0 |

When `fatal: true` the connection is dropped. `illegal_action` / `illegal_choice` are `fatal: false`
and the match goes on:

- `illegal_action`: the server **substitutes `end_turn`** for that request and moves on. Do **not**
  send another `response` for the same `request_id` (it would be read as the answer to the next question).
  Returning a `legal_actions` element verbatim never triggers this.
- `illegal_choice`: the server **re-sends the same prompt** (`resent: true`) and waits for a valid
  `choice`. If invalid choices keep coming (64 in a row), the game ends as a draw (`InternalError`).

**`invalid_deck`** comes with `deck_errors`, a machine-readable list of reasons (cards are slugs).
Each element has a `kind`:

| `kind` | Fields | Meaning |
|---|---|---|
| `unknown_card` | `slug` | The server does not know this slug |
| `zero_count` | `slug` | A line with count 0 |
| `wrong_size` | `actual`, `expected` | Total card count is not the required size (60) |
| `duplicate_exceeded` | `slug`, `count`, `name`?, `slugs`? | Too many cards with the **same name** (reprints with different slugs are added up; basic Energy is exempt). `count` = total, `slug` = the first matching slug, `name` = card name, `slugs` = every matching slug |
| `ace_spec_conflict` | `count` | More than one ACE SPEC card |
| `radiant_distinct_exceeded` | `distinct`, `count`? | 2 or more Radiant Pokémon in total. `distinct` = number of different Radiant cards, `count` = total copies |
| `unsupported_regulation` | `slug`, `mark` | The card's regulation mark is not allowed |

Keys marked `?` may be absent (older servers do not send them).

```json
{ "type": "error", "code": "invalid_deck", "message": "deck rejected: ...", "fatal": true,
  "deck_errors": [
    { "kind": "wrong_size", "actual": 59, "expected": 60 },
    { "kind": "duplicate_exceeded", "slug": "ultra-ball", "count": 5,
      "name": "ハイパーボール", "slugs": ["ultra-ball"] } ] }
```

`deck_errors` is absent for every other error code.

---

## 4. AI → Server (`ClientMessage`)

### `subscribe` (AI → SV)

Sent first after connecting. Its **intent** routes you into a match.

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

| Key | Type | Description |
|---|---|---|
| `match_id` | string | Empty when new. Set only on reconnect |
| `session_token` | string | Only on reconnect |
| `from_seq` | uint | `0` on the first connection |
| `participant_id` / `auth_token` / `bucket` | string | For ladder intent (empty otherwise) |
| `room` | string | Reliably pairs two connections with the same room |
| `vs_bot` | string | Names a built-in server bot as the opponent (empty = none) |
| `decklist` | object? | BYO deck. `{name?, cards:[{slug, count}]}`. The server resolves and validates it (rejection → `invalid_deck`) |
| `display_name` | string | Name shown on the arena web page (live / recent matches). Optional; if empty the server picks one (`"guest"`). Not used for ladder (`participant_id` is shown instead). The bundled `connect` sends `--name`, defaulting to the `--bot` name |
| `agent` | object? | Optional `{name: string, version: string}`: the name and version of the playing agent (model). Self-reported, not verified by the server. Omit the key when you do not declare it (older clients never send it). Recorded in the seat of the ladder match record. The bundled `connect` sends it with `--agent-name NAME --agent-version VER` (both together; giving only one is an error) |

Intent priority (server side): known `session_token` → reconnect / `vs_bot` → vs-bot /
`participant_id` → ladder / `room` → room / **otherwise (no intent) → rejected**
(anonymous "open" auto-matching has been removed).

### `response` (AI → SV)

```json
{ "type": "response", "request_id": "r-0050",
  "action": { "id": "use_attack", "attack_index": 1 } }
```

`action` must be an object that **exactly matches** one of the `legal_actions`.

### `choice` (AI → SV)

```json
{ "type": "choice", "request_id": "p-0050-1", "selected": [77] }
```

| Key | Type | Description |
|---|---|---|
| `selected` | `[uint]` | List of chosen entity_ids, etc. Within the `[min, max]` range (required; may be `[]`) |
| `counts` | `[uint]`? | Counts / distribution (omitted when empty) |
| `yes` | bool? | yes/no, first-or-second (omitted when not needed) |
| `branch_index` | uint? | Index of a branch choice (omitted when not needed) |

Which one to fill in per `kind` is in [§7](#7-prompts-promptdto-and-responses).

### `pong` (AI → SV)

```json
{ "type": "pong", "last_seen_seq": 0 }
```

`last_seen_seq` is the seq of the last event you received (`0` is fine for a simple implementation).
The current server does not send `ping`; a `pong` is ignored, even while the server waits for your answer.

---

## 5. State schema

The contents of `request.state` (and some `prompt.state`). All **masked to your point of view**.

```json
{
  "turn": 6,
  "phase": "main",
  "active_player": "me",
  "stadium": { "entity_id": 440, "card": "jamming-tower" },
  "me":  { "...": "PlayerView (fully public)" },
  "opp": { "...": "PlayerView (hand / deck / prizes are hidden)" }
}
```

- `phase`: a **string** (open set). The values the server currently emits are `"turn_start"` /
  `"draw"` / `"main"` / `"end_of_turn"` / `"between_turns"` / `"turn_end"`. `"end_of_turn"` is the end
  of a turn, before the Pokémon Checkup; during it the player whose turn it is may get prompts outside
  an action (`select_ability_order`, `choose_yes_no`, `choose_from_zone`, ...). Tolerate (ignore / treat
  as a default) any value you don't recognize, so a future addition doesn't break you — the bundled
  bots don't branch on `phase` at all.
- `active_player`: `"me"` / `"opp"`.
- `stadium`: the stadium in play (no key if none).

### `PlayerView`

```json
{
  "active": { "...": "PokemonInPlay (no key if none)" },
  "bench": [ "...PokemonInPlay × 0–5" ],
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

| Key | Type | Description |
|---|---|---|
| `active` | PokemonInPlay? | The active spot (no key if absent) |
| `bench` | array | 0–5 benched Pokémon |
| `hand` | `[EntityDto]` | Hand. **Yours has `card`; the opponent's has no `card` (null)**, except cards that were revealed to you. A revealed card can go back to `null` (e.g. after the opponent picks cards from their hand without showing which) — don't assume it stays visible |
| `deck_size` | uint | Number of cards in the deck (contents/order are hidden) |
| `discard` / `lost_zone` | `[EntityDto]` | Fully public |
| `prizes` | `[EntityDto]` | Prizes. Face-down prizes have no `card` (null). **Face-up prizes** (turned over by a card effect) and prizes revealed to you have `card` |
| `*_this_turn` | bool | Whether energy was hand-attached / a supporter was played this turn |
| `had_ko_last_turn` | bool | Whether one of your Pokémon was KO'd during the opponent's previous turn |

### `EntityDto`

```json
{ "entity_id": 30, "card": "boss-s-orders" }
```

`card` is a slug. If undisclosed, **the key itself is absent** (= null).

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

| Key | Type | Description |
|---|---|---|
| `stage` | string | `"basic"` / `"stage_1"` / `"stage_2"`, etc. |
| `evolution_stack` | `[uint]` | entity_ids of the pre-evolutions |
| `hp_max` / `damage` | uint | Max HP in play (including increases/decreases from tools, abilities and stadiums) / damage on it (damage counters × 10) |
| `energy_attached` | `[EntityDto]` | Attached energy |
| `tool_attached` | EntityDto? | Attached tool (no key if none) |
| `tool_attached_extra` | EntityDto? | A second attached tool, for Pokémon that can have up to 2 tools (no key if none) |
| `status_conditions` | `[string]` | `poisoned`/`burned`/`asleep`/`paralyzed`/`confused` ([§10](#10-status-conditions)) |
| `abilities_used_this_turn` | `[uint]` | Indices (in the current top card) of abilities used this turn. The server tracks used abilities by name, so if the top card is replaced, only abilities with the same name count as used |
| `turn_in_play` | uint | Number of turns since this individual entered play (e.g. summoning-sickness checks) |

---

## 6. Actions (`ActionDto`)

Each element of `legal_actions` / `response.action`. Identified by `id` (snake_case).

| `id` | Extra fields | Description |
|---|---|---|
| `play_card` | `entity_id`, `target`? | Play a card from hand (item/supporter/stadium/energy/Pokémon/evolution) |
| `use_ability` | `entity_id`, `ability_index` | An activated ability of a Pokémon in play |
| `use_in_hand_ability` | `entity_id`, `ability_index` | An activated ability of a card in hand |
| `use_stadium_effect` | `stadium_entity_id` | An activated stadium |
| `retreat` | `to_bench_index`, `energy_to_discard`? | Retreat (swap with bench N; entity_ids of energy to discard) |
| `use_attack` | `attack_index`, `from_bench`? | An attack of the active Pokémon (energy requirement already checked by the server). See below |
| `end_turn` | — | End your turn |
| `discard_fossil` | `entity_id` | Optionally discard a fossil in play |
| `concede` | — | Concede. Not listed in `legal_actions`, but you can answer any `request` on your turn with it; the match ends with the opponent winning (`reason: "Concession"`). Since protocol 1.1.0 |

**How `retreat` is listed**: `legal_actions` lists, for each Benched Pokémon to retreat to, **every** way of paying the
Retreat Cost (`energy_to_discard` = the set of Energy discarded from the Active Pokémon; which Energy pays is the player's
choice). Order: by bench index; within one bench slot, sets with fewer cards first; with the same number of cards, sets
containing more of the earlier-attached Energy first. A valid set satisfies "cards ≤ Retreat Cost ≤ total units" (an
Energy that provides several units counts as any number from 1 up to its own units). **Sets that differ only by swapping
Energy cards with the same card name are listed once** (the earlier-attached one represents them). Answer with one of the
`legal_actions` exactly (including the entity_ids in `energy_to_discard`). With a Retreat Cost of 0 there is one action
per bench slot with an empty `energy_to_discard`. (Server change of 2026-12-11; earlier only one way of paying was listed.)

`target` (the target of `play_card`, etc.) is an object with a `kind`:

| `target.kind` | Extra | Description |
|---|---|---|
| `own_active` / `opp_active` | — | Your / the opponent's active spot |
| `own_bench` / `opp_bench` | `index` | Your / the opponent's bench slot N |
| `stadium` | — | The stadium |

Example: `{ "id": "play_card", "entity_id": 30, "target": { "kind": "opp_active" } }`

**Which attack `use_attack` means** is given by `attack_index` together with `from_bench`:

- No `from_bench` (no key): the `attack_index`-th of the attacks the Active Pokémon can use, in the
  order **attacks written on its card → attacks of its pre-evolutions (if an effect allows) → attacks
  granted by an attached tool**. If it only has the attacks on its card, this equals the card's attack number.
- With `from_bench` (an entity_id of one of your Benched Pokémon): an attack of that Benched Pokémon,
  used by the Active Pokémon through an effect such as Mew ex's "Memory Spiral" ("can use all attacks
  of your Benched Pokémon"). `attack_index` is the attack number **on that Benched Pokémon's card**.

```json
{ "id": "use_attack", "attack_index": 0, "from_bench": 214 }
```

> **Just pick.** In `response`, return a `legal_actions` element verbatim — you do not need
> to assemble the fields yourself. The server compares it with `legal_actions` **exactly**, so keep
> every key (e.g. a client that drops `from_bench` would send a different action).

---

## 7. Prompts (`PromptDto`) and responses

The mapping from each `prompt.kind` to its fields and to the fields you fill in `choice`.
**This is "the response spec".**

| `kind` | prompt fields | Fill in `choice` |
|---|---|---|
| `choose_from_zone` | `zone`, `options:[EntityDto]`, `units`?, `for_pokemon`? | `selected` = entity_ids to pick ([min,max] of them). With `units`, see "Choosing Energy by amount" below |
| `choose_target_pokemon` | `targets:[uint]` | `selected` = `min`..`max` of the `targets` (usually 1; can be more, see below) |
| `choose_initial_active` | `eligible:[uint]` | `selected` = `[1 Pokémon]` (first active) |
| `place_initial_bench` | `eligible:[uint]`, `bench_max` | `selected` = the subset to bench |
| `replace_active_after_ko` | `bench_options:[uint]` | `selected` = `[1 Pokémon]` (promote after a KO) |
| `distribute_damage` | `eligible:[uint]`, `total`, `per_target_max`? | `selected` = targets, `counts[i]` = amount placed on selected[i] |
| `attach_energy_to` | `energy_options:[uint]`, `pokemon_eligible:[uint]` | `selected` = `[energy, Pokémon]` |
| `discard_from_attached` | `eligible:[uint]`, `kind_filter` | `selected` = entities to remove |
| `reorder_cards` | `cards:[uint]`, `destination` | `selected` = the reordered order |
| `peek_and_reorder` | `peeked:[uint]`, `destination` | `selected` = the reordered order |
| `select_ability_order` | `entries:[uint]` | `selected` = resolution order (a permutation of `entries`) |
| `assign_energy_to_targets` | `energies:[uint]`, `pokemon_eligible:[uint]` | `selected` = energy subset, `counts[i]` = index into `pokemon_eligible`. When **moving Energy that is already in play** (`energies` are attached to Pokémon in play, e.g. Energy Mixer / Iron Shake), an Energy **may not be assigned to the Pokémon it is currently attached to** (moving means to another Pokémon; which Pokémon it is on is visible in `state` → `energy_attached`). Doing so gets `illegal_choice` and the prompt is sent again (`message` looks like `AssignedToCurrentHost { energy: EntityId(N) }`). Leave Energy you do not move out of `selected` (since 2026-12-11; before that, such an assignment was accepted as "not moved"). Does not apply to attaching from the deck / hand / discard pile |
| `pick_amount_from_each` | `sources:[[uint,uint]]`, `dest` | `counts[i]` = amount taken from `sources[i]` |
| `choose_yes_no` | `prompt_text` | `yes` = true/false |
| `choose_first_or_second` | (none) | `yes` = true (you go first) / false |
| `choose_one_branch` | `branch_count`, `labels:[string]`, `original_indices`?`:[uint]` | `branch_index` = 0..branch_count (index in the list as sent). See below |
| `choose_opponent_attack` | `attack_count`, `labels:[string]` | `branch_index` = 0..attack_count |
| `choose_status_to_remove` | `target`, `statuses:[string]` | `branch_index` = index into `statuses` |
| `pick_attack_to_copy` | `candidates:[[uint,[string]]]` | `selected` = `[Pokémon]`, `branch_index` = index of that attack. When `min` is 0 ("you may"), `selected: []` chooses none. It is asked even with a single candidate |
| `prize_hand_swap_choice` | `prize:uint`, `hand:uint` | `yes` = whether to swap (`selected` is `[]`). The effect has already picked one opponent's prize (now face up) and one card from the opponent's hand (shown to you) |
| `choose_prize` | `face_up:[EntityDto]`, `face_down:uint` | `selected` = `[a face-up prize's entity_id]` to take it, or `[]` to take a face-down prize (only when `face_down > 0`; then `min` is 0). `max` is 1 |

> When in doubt, the `random` bot's implementation ([`src/bots/random.rs`](../src/bots/random.rs))
> is a safe example response for every kind. Fields that don't apply may be omitted
> (`counts: []` / `yes: null` / `branch_index: null`).

**`choose_target_pokemon` with several targets.** `min`/`max` can be greater than 1. For example when
the Bench limit goes down (a stadium that raised it leaves play, etc.), `targets` = all of your Benched
Pokémon and `min = max = the number over the limit`; the chosen Pokémon are discarded with their
attached cards (not Knocked Out). This can come to the player whose turn it is not, and outside a turn.
When there is only one way to choose (`min = max = number of targets`), the server does not ask and
picks all of them.

**Choosing Energy by amount (`choose_from_zone.units`).** For "choose N Energy and discard / move it"
when some candidate counts as 2 or more Energy, the prompt carries
`units: { "required": N, "option_units": [...] }` (`option_units[i]` = how many Energy `options[i]`
counts as). A card counts as anywhere from 1 up to its own amount, so a valid `selected` satisfies
**`number of cards ≤ required ≤ Σ option_units of the chosen cards`** (no duplicates, from `options`).
`min`/`max` are not used for this check, but `min == max` is set to a card count that is always valid,
so a client that ignores `units` and picks `min..=max` cards is still correct. Without `units` the key is absent.

```json
{ "type": "prompt", "kind": "choose_from_zone", "zone": "deck",
  "options": [ { "entity_id": 210, "card": "ignition-energy" }, { "entity_id": 211, "card": "fire-energy" } ],
  "units": { "required": 2, "option_units": [3, 1] }, "min": 2, "max": 2, "...": "..." }
```

Here `[210]` and `[210, 211]` are valid; `[211]` is not enough.

**`choose_from_zone.for_pokemon`** is the entity_id of the Pokémon in play this choice is for, sent by
effects that go through your Pokémon one at a time ("attach a card from your deck to each of your
Pokémon"): one prompt per Pokémon, and the chosen card is attached to `for_pokemon`. The reply is the
same as usual. Absent otherwise.

**`choose_one_branch`.** For trainer and ability effects that say "choose 1", branches that would do
nothing are not offered (`labels` is narrowed the same way); attack effects always offer every branch.
`branch_index` is always the index in the list as sent. When the list was narrowed, `original_indices`
gives, for each offered branch, its position on the card (e.g. `labels` [Tool, Stadium] with
`original_indices` [0, 2]). Absent when nothing was narrowed.

**Order of effects (`select_ability_order`)** can come outside an action: at the end of a turn (to the
player whose turn it is), at step 2 of the Pokémon Checkup (to the player who takes the next turn), and
after taking damage from an attack (to the player whose Pokémon took the damage). It is only asked
when the order can change the result.

---

## 8. Events (`EventDto`)

A list of `event.kind`. A bot need not respond to these; they are for reference
(the board is reflected in the next `request.state`).

| `kind` | Main `data` | | `kind` | Main `data` |
|---|---|---|---|---|
| `game_start` | `p1_deck_size`, `p2_deck_size` | | `attach_energy` | `player`, `energy`, `to` |
| `decide_first_player` | `result` | | `attach_tool` | `player`, `tool`, `to` |
| `setup_complete` | — | | `evolve` | `player`, `from`, `to`, `origin`? |
| `deal_initial_hand` | `player`, `entities` | | `retreat_pokemon` | `player`, `from`, `to_bench_index` |
| `mulligan` | `player`, `count` | | `use_ability` | `player`, `entity`, `ability_index` |
| `place_active` / `place_bench` | `player`, `entity` (+`index`) | | `declare_attack` | `player`, `entity`, `attack_index`, `from_bench`? |
| `place_prizes` | `player`, `entities` | | `apply_damage` | `target`, `amount` |
| `turn_start` | `turn`, `active_player` | | `healed` | `entity`, `amount` |
| | | | `survived_knockout` | `entity`, `removed` (since 1.2.0) |
| `draw_card` | `player`, `entity`, `deck_size_after` | | `damage_counter_moved` | `source`, `target`, `count` |
| `play_item`/`play_supporter`/`play_stadium` | `player`, `entity`, `card` | | `knock_out` | `entity` |
| `turn_end` / `checkup` (`checkup`: start of Pokémon Checkup; `turn_end`: just before the next turn; since 1.1.0) | — | | `take_prize` | `player`, `entity` |
| `internal` | `name` (coarse notification) | | `apply_status` / `remove_status` | `entity`, `status` |
| `live_caught_up` | — (end of reconnect replay) | | `coin_flip` | `purpose`, `result` |
| | | | `game_end` | `winner`?, `reason` |

- `evolve.origin`: `"hand_action"` (evolved from hand as a normal action) / `"hand_effect"` (an effect
  put a card from hand on it, e.g. Rare Candy) / `"deck_effect"` (an effect put a card from the deck on it).
  May be absent (older servers).
- `survived_knockout`: the Pokémon did not get Knocked Out and stays with 10 HP left (Hero's Cape-type effects).
  `removed` is the damage taken off (not healing); the preceding `apply_damage` carries all the damage placed.
- `declare_attack.from_bench`: present only when an attack of a Benched Pokémon was used (same meaning as
  in `use_attack`).
- `internal.name` is an engine event name with no dedicated payload (the board change shows up in the
  next `request.state`), e.g. `moved` / `drew` / `deck_shuffled` (only when the whole deck is shuffled) /
  `devolve` / `pokemon_card_replaced` (only the top card of a Pokémon in play was swapped for another card;
  two `moved` follow) / `card_revealed` / `hand_concealed` (the opponent moved cards from their hand without
  showing which, so which hand card is which is no longer known; masking reflects this) /
  `use_stadium_effect` / `choice_received`. **New names get added — skip names you don't know.**

> The table above is the **complete current set** of `kind`s (the `internal` names are an open set). New kinds
> may be added. The reference Rust client (crate 1.2.0 and later) reads a `kind` it doesn't know as
> `EventDto::Unknown` (dropping its `data`) instead of failing. ⚠️ Crate 1.1.1 and earlier fail to read an
> unknown `kind` and stop the match — update. A client written in another language should likewise
> **ignore kinds it doesn't recognize** (a bot only has to act on `game_end`; the board is reflected in the
> next `request.state` regardless).

---

## 9. Clock

Bundled in `request` / `prompt` and some `event`s:

```json
{ "my_remaining_ms": 487320, "opp_remaining_ms": 512840,
  "running_for": "me", "my_deadline_unix_ms": 1746541842500 }
```

- `my_remaining_ms` / `opp_remaining_ms`: **remaining total time** (milliseconds).
- `running_for`: `"me"` / `"opp"` / `"none"` (stopped).
- `my_deadline_unix_ms` (only when `running_for == "me"`): the **effective deadline for this response**
  (absolute unix ms). Computed as `now + min(total remaining, per-move cap)`, so because it
  **reflects the per-move cap it can be earlier than the total remaining**. If the bot does not
  return `response`/`choice` by this time, it loses on time. `my_deadline_unix_ms - now` gives
  "the time left for this move". Omitted when unlimited (no deadline).
- Example: the arena is "10 min total + 30 s per move", so even early on `my_deadline_unix_ms ≈ now + 30s`.
- `my_remaining_ms` is affected by network latency, so for tight budgeting it is more accurate
  to compare `my_deadline_unix_ms` against your own local clock.

---

## 10. Status conditions

Values of `status_conditions` / `apply_status`:

| `status` | Effect |
|---|---|
| `asleep` | Cannot act (Asleep) |
| `burned` | Damage counters at the Pokémon Checkup + coin to recover (Burned) |
| `confused` | Coin on attack declaration; on tails it fails + self-damage (Confused) |
| `paralyzed` | Cannot act; cleared at the end of the next turn (Paralyzed) |
| `poisoned` | Damage counters at the Pokémon Checkup (Poisoned) |

---

## 11. Information masking (anti-cheat)

The server holds the full state internally and hides it per point of view before sending.
What a bot **cannot see**:

- The contents of the opponent's hand (each entity in `opp.hand` has no `card` = null; only the count is known),
  except cards revealed to you
- The contents of either deck (`deck_size` only; order is also hidden)
- The contents of face-down prizes (`prizes`) (the entities exist but `card` is null)

**What is visible**: your own hand / both sides' field (active, bench, attached energy, tools) /
discard / lost zone / stadium.

Because an `entity_id` refers to the same card throughout the match, you can track "the card that
was searched out earlier" afterward.

---

## 12. Options query

Since protocol 1.2.0 you can ask the server **"in this position, what can be chosen?"**: send the messages you
received during a match, up to the turn `request` you want to look at, and the server rebuilds that position and
returns its candidates — the turn actions, or (if you also name an action) the candidates of the question that
action leads to. Nothing is written to matches, the ladder, ratings or match records.

The public arena runs it with a single worker and a 10 s limit per query, so queries may be refused while it is
busy (`query_unavailable` / `busy`).

### The connection

Open a **separate connection** (same URL as for matches) and make `options_query` its first message: that
connection becomes a query connection. You can send several queries on it, one at a time; each gets exactly one
reply (`options_result` or `error`, with the same `query_id`). An idle query connection is closed after 300 s.

```json
{ "type": "options_query", "query_id": "q1", "input": { "wire": { ... }, "action": null } }
```

### `input` — the `wire` form

```jsonc
{ "wire": {
    "messages": [ { "type": "subscribed", ... }, { "type": "event", ... }, ...,
                  { "type": "request", ... } ],          // the last one is the request to look at
    "my_deck": [ /* your 60 slugs */ ],
    "opponent_deck": [ /* a guess at the opponent's 60 slugs; optional (= my_deck) */ ],
    "seed": 7 },
  "action": { "id": "play_card", "entity_id": 12 },      // optional: one of that request's legal_actions, verbatim
  "answers": [ { "selected": [33], "counts": [], "yes": null, "branch_index": null } ],  // optional
  "coins": ["heads", "tails"] }                          // optional
```

- `messages`: everything the server sent you, in the order received, from `subscribed` to the `request` you are
  asking about (which must be **your own turn's `request`**; you cannot start from a `prompt` or from the opponent's
  turn). Include every `event` / `request` / `prompt` in between: card identities seen earlier and this/last turn's
  events are read from them. Other types are skipped, and re-sent events (`seq` not larger than before) are skipped.
  With this crate, [`QueryLog`](../src/query.rs) records them for you, or reads them back from a `connect` log
  (`raw.jsonl`).
- Hidden cards (deck, face-down prizes, the opponent's hand) are filled from the decks and `seed`. The opponent's deck
  is a guess; it is adjusted to the opponent cards you have seen.
- `action`: an element of that `request`'s `legal_actions` (match entity numbers). Omit it to get the turn actions.
- `answers`: answers to the questions that come after the action, in order (the body of a `choice`, without
  `request_id`). **Write an answer even for a question with only one candidate.** Their entity numbers are the
  **query's** numbers (as returned in the previous result's question).
- `coins`: results for coin flips during the action and answers, used in order. If they run out and another coin is
  flipped, the query is refused (`coins_exhausted`). Omit to flip with `seed`.
- A whole match's messages can approach 1 MB; the server accepts up to 8 MiB per query message by default.

(There is also a `board` form, which takes a full board in the upstream `decision-boards-v2` shape instead of
`wire`; it is meant for tools that build boards themselves and is not covered here.)

### `options_result`

```jsonc
{ "type": "options_result", "query_id": "q1", "result":
  { "outcome": "decision", "player": 1,
    "decision": { "kind": "action", "legal_actions": [ /* same shape as request.legal_actions */ ] },
    //       or { "kind": "prompt", "prompt": { "kind": "choose_from_zone", /* same shape as a prompt */ "min": 1, "max": 1 } }
    "entities": { "sides": [ { /* P1: board location → entity number */ }, { /* P2 */ } ], "stadium": null },
    "filled": [51, 52],
    "approximations": [ { "kind": "viewer_hidden_zone_knowledge", "cards": [] } ],
    "wire_entities": { "3": 117, "12": 130 } } }
// or, if the action and answers ended the game:
{ "type": "options_result", "query_id": "q1", "result":
  { "outcome": "game_over", "winner": 2, "reason": "PrizeTaken", "approximations": [] } }
```

- `player` is the seat (`1` / `2`) that answers next; it can differ from the seat that acted (e.g. choosing a new
  Active Pokémon after a Knock Out).
- Entity numbers in `legal_actions`, the question's candidates and `entities` are the **query's** numbers.
  `wire_entities` maps them to the match's entity numbers (only entities visible in the match; cards whose
  identity you never saw, such as deck contents, have none). For the same input the numbers are the same every time.
- `filled`: hidden cards whose identity was filled from the decks rather than known (if one shows up as a candidate,
  its identity is a guess).
- `approximations`: state that the messages do not carry (e.g. which Supporter was played, face-up prizes) was
  built as "nothing happened"; each entry names the kind and the cards it affects.

### Errors

Refusals come as `error` with `query_id` and a machine-readable `query_error` (`kind` tells the reason):

| `code` | `query_error.kind` | When |
|---|---|---|
| `invalid_query` | `invalid_input` (`reason`) | `input` cannot be read (wrong type, missing field, unknown field, neither or both of `wire` / `board`) |
| `invalid_query` | `wire` (`reason`) | No position can be built from `messages` (no `subscribed`, the last one is not your turn's `request`, an identity under an evolution is unknown, ...) |
| `invalid_query` | `board` (`reason`) | The position contradicts the decks (e.g. a seen card is not in `my_deck`) |
| `query_rejected` | `action_rejected` (`reason`) | `action` is not in the request's `legal_actions` / the engine could not perform it |
| `query_rejected` | `answer_rejected` (`index`, `reason`) | The `index`-th answer (0-based) does not fit the question at that point |
| `query_rejected` | `coins_exhausted` (`given`, `answer`) | More coins were flipped than `coins` holds |
| `query_rejected` | `engine` (`reason`) | The engine failed (a server bug; it is logged on the server) |
| `query_timeout` | `timeout` (`timeout_ms`) / `memory` / `worker_failed` | The query took too long / too much memory / its worker died |
| `query_unavailable` | `no_workers` / `busy` (`waited_ms`) | The server does not take queries / all workers stayed busy |
| `invalid_query` | `not_a_query` / `invalid_message` (`reason`) | A non-`options_query` message / unreadable JSON on a query connection (no `query_id`) |
| `invalid_query` | `too_large` (`size`, `max`) | The message is over the size limit. **Only this one closes the connection** |

Every other refusal keeps the connection open, so you can send the next query.

### The `query` command

```sh
cargo run --release --bin query -- --log target/matches/<match>/raw.jsonl --list
cargo run --release --bin query -- --server wss://arena.ptcgtools.com \
  --log target/matches/<match>/raw.jsonl --deck decks/dragapult-ex.yaml --request 5 [--action 2] [--opponent-deck PATH]
```

`--list` numbers the turn `request`s in a `connect` log; `--request N` picks one (default: the last),
`--action K` asks what comes after its `K`-th legal action (0-based). The server's reply is printed as JSON.
