//! wire 契約テスト: サーバ (本体 PTCG AI Battle Platform) と同一 JSON になることを固定する。
//!
//! 本体の `engine-runtime` が出す JSON とバイト一致しないと通信できない。ここでは代表的な
//! メッセージについて「サーバが送ってくる JSON 文字列」をそのままデシリアライズできること、
//! および「クライアントが送る JSON」が期待形になることを検証する。型を共有しない契約の砦。

use ptcg_dragapult_bots::wire::action::{Action, ActionTarget, EntityId};
use ptcg_dragapult_bots::wire::event::{EventDto, EvolveOrigin, WirePlayerId};
use ptcg_dragapult_bots::wire::protocol::{
    ChoiceMsg, ClientMessage, DeckErrorDto, EnergyUnitsDto, ErrorCode, ErrorMsg, PromptDto,
    ResponseMsg, ServerMessage, SubscribeMsg,
};
use ptcg_dragapult_bots::wire::state::EntityDto;

/// サーバが送る `request` メッセージ (state + legal_actions + clock) を受信できる。
#[test]
fn deserializes_server_request() {
    let json = r#"{
        "type": "request",
        "request_id": "r-1",
        "resent": false,
        "state": {
            "turn": 3,
            "phase": "main",
            "active_player": "me",
            "me": {
                "active": {"entity_id": 10, "card": "dragapult-ex", "stage": "stage_2",
                    "evolution_stack": [8,9], "hp_max": 320, "damage": 0,
                    "energy_attached": [{"entity_id": 20, "card": "fire-energy"}],
                    "status_conditions": [], "abilities_used_this_turn": [],
                    "is_terastallized": false, "turn_in_play": 2},
                "bench": [], "hand": [{"entity_id": 30, "card": "boss-s-orders"}],
                "deck_size": 40, "discard": [], "lost_zone": [], "prizes": [],
                "energy_attached_this_turn": false, "supporter_played_this_turn": false,
                "mulligan_count": 0
            },
            "opp": {
                "bench": [], "hand": [{"entity_id": 99}], "deck_size": 40,
                "discard": [], "lost_zone": [], "prizes": [],
                "energy_attached_this_turn": false, "supporter_played_this_turn": false,
                "mulligan_count": 0
            }
        },
        "legal_actions": [
            {"id": "use_attack", "attack_index": 1},
            {"id": "end_turn"}
        ],
        "clock": {"my_remaining_ms": 0, "opp_remaining_ms": 0, "running_for": "me"}
    }"#;
    let msg: ServerMessage = serde_json::from_str(json).expect("deserialize request");
    let ServerMessage::Request(req) = msg else {
        panic!("expected request");
    };
    assert_eq!(req.state.turn, 3);
    assert_eq!(req.legal_actions.len(), 2);
    // 相手の hand は card: null (未公開) → None。
    assert!(req.state.opp.hand[0].card.is_none());
    // 自分側 active の装着エネ slug が読める。
    assert_eq!(
        req.state.me.active.as_ref().unwrap().energy_attached[0]
            .card
            .as_deref(),
        Some("fire-energy")
    );
}

/// サーバが送る `prompt` (ChooseFromZone) を受信できる。
#[test]
fn deserializes_server_prompt() {
    let json = r#"{
        "type": "prompt",
        "request_id": "p-1",
        "parent_request_id": "r-1",
        "resent": false,
        "kind": "choose_from_zone",
        "zone": "my_deck",
        "options": [{"entity_id": 1, "card": "budew"}, {"entity_id": 2}],
        "min": 1,
        "max": 1,
        "clock": {"my_remaining_ms": 0, "opp_remaining_ms": 0, "running_for": "none"}
    }"#;
    let msg: ServerMessage = serde_json::from_str(json).expect("deserialize prompt");
    let ServerMessage::Prompt(p) = msg else {
        panic!("expected prompt");
    };
    assert!(matches!(p.kind, PromptDto::ChooseFromZone { .. }));
    assert_eq!(p.min, 1);
}

/// サーバが送る `event` (game_end) を受信し winner/reason を読める。
#[test]
fn deserializes_game_end_event() {
    let json = r#"{
        "type": "event",
        "seq": 90,
        "actor": "system",
        "timestamp_unix_ms": 0,
        "replayed": false,
        "kind": "game_end",
        "data": {"winner": "p1", "reason": "prize_taken"}
    }"#;
    let msg: ServerMessage = serde_json::from_str(json).expect("deserialize event");
    let ServerMessage::Event(ev) = msg else {
        panic!("expected event");
    };
    assert_eq!(
        ev.event,
        EventDto::GameEnd {
            winner: Some(WirePlayerId::P1),
            reason: "prize_taken".to_string(),
        }
    );
}

/// 未知の event kind が来ても (サーバが新 variant を足しても) デシリアライズ自体は通り、
/// GameEnd 判定に影響しない。
#[test]
fn deserializes_unknown_internal_event() {
    let json = r#"{
        "type": "event", "seq": 1, "actor": "me", "timestamp_unix_ms": 0,
        "replayed": false, "kind": "turn_start", "data": {"turn": 1, "active_player": "p1"}
    }"#;
    let msg: ServerMessage = serde_json::from_str(json).expect("deserialize turn_start");
    assert!(matches!(msg, ServerMessage::Event(_)));
}

/// クライアントが送る `response` (use_attack) が期待 JSON になる。
#[test]
fn serializes_client_response_use_attack() {
    let msg = ClientMessage::Response(ResponseMsg {
        request_id: "r-1".to_string(),
        action: Action::UseAttack {
            attack_index: 1,
            from_bench: None,
        },
    });
    let v = serde_json::to_value(&msg).unwrap();
    assert_eq!(v["type"], "response");
    assert_eq!(v["action"]["id"], "use_attack");
    assert_eq!(v["action"]["attack_index"], 1);
}

/// PlayCard の entity_id は素の数値、target は kind タグ付き。
#[test]
fn serializes_play_card_with_target() {
    let a = Action::PlayCard {
        entity_id: EntityId(30),
        target: Some(ActionTarget::OppActive),
    };
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v["id"], "play_card");
    assert_eq!(v["entity_id"], 30);
    assert_eq!(v["target"]["kind"], "opp_active");
}

// ============================================================================
// 上流 2026-06-12 以降の追加・変更 (受信できること + 書き戻すと同じ JSON になること)
// ============================================================================

const CLOCK: &str = r#"{"my_remaining_ms":0,"opp_remaining_ms":0,"running_for":"none"}"#;

/// サーバの JSON を `ServerMessage` として読み、書き戻した JSON 値が元と同じであることを確かめる
/// (読み落としたキーや、上流と違う skip/default があると一致しない)。
fn server_roundtrip(json: &str) -> ServerMessage {
    let msg: ServerMessage = serde_json::from_str(json).expect("deserialize");
    let original: serde_json::Value = serde_json::from_str(json).unwrap();
    let back = serde_json::to_value(&msg).unwrap();
    assert_eq!(back, original, "re-serialized JSON differs");
    msg
}

fn prompt_kind(json: &str) -> PromptDto {
    let ServerMessage::Prompt(p) = server_roundtrip(json) else {
        panic!("expected prompt");
    };
    p.kind
}

fn event_of(json: &str) -> EventDto {
    let ServerMessage::Event(ev) = server_roundtrip(json) else {
        panic!("expected event");
    };
    ev.event
}

/// a1: choose_prize (オモテのサイドがあるときだけ来る)。
#[test]
fn deserializes_choose_prize_prompt() {
    let json = format!(
        r#"{{"type":"prompt","request_id":"p-0031","parent_request_id":"","resent":false,"kind":"choose_prize","face_up":[{{"entity_id":512,"card":"pikachu-ex"}}],"face_down":2,"min":0,"max":1,"clock":{CLOCK}}}"#
    );
    assert_eq!(
        prompt_kind(&json),
        PromptDto::ChoosePrize {
            face_up: vec![EntityDto {
                entity_id: 512,
                card: Some("pikachu-ex".to_string()),
            }],
            face_down: 2,
        }
    );
}

/// a2: prize_hand_swap_choice は prize / hand (u32 1 つずつ)。応答は yes だけ。
#[test]
fn prize_hand_swap_choice_new_shape_and_yes_only_reply() {
    let json = format!(
        r#"{{"type":"prompt","request_id":"p-0040","parent_request_id":"r-0039","resent":false,"kind":"prize_hand_swap_choice","prize":505,"hand":731,"min":0,"max":0,"clock":{CLOCK}}}"#
    );
    assert_eq!(
        prompt_kind(&json),
        PromptDto::PrizeHandSwapChoice {
            prize: 505,
            hand: 731
        }
    );
    let reply = ClientMessage::Choice(ChoiceMsg {
        request_id: "p-0040".to_string(),
        selected: vec![],
        counts: vec![],
        yes: Some(true),
        branch_index: None,
    });
    assert_eq!(
        serde_json::to_string(&reply).unwrap(),
        r#"{"type":"choice","request_id":"p-0040","selected":[],"yes":true}"#
    );
}

/// a3〜a5: attach_tool / healed / damage_counter_moved (以前は受信で deserialize に失敗していた)。
#[test]
fn deserializes_new_events() {
    assert_eq!(
        event_of(
            r#"{"type":"event","seq":120,"actor":"me","timestamp_unix_ms":0,"replayed":false,"kind":"attach_tool","data":{"player":"p1","tool":233,"to":210}}"#
        ),
        EventDto::AttachTool {
            player: WirePlayerId::P1,
            tool: 233,
            to: 210
        }
    );
    assert_eq!(
        event_of(
            r#"{"type":"event","seq":121,"actor":"opp","timestamp_unix_ms":0,"replayed":false,"kind":"healed","data":{"entity":210,"amount":30}}"#
        ),
        EventDto::Healed {
            entity: 210,
            amount: 30
        }
    );
    assert_eq!(
        event_of(
            r#"{"type":"event","seq":122,"actor":"opp","timestamp_unix_ms":0,"replayed":false,"kind":"damage_counter_moved","data":{"source":210,"target":305,"count":2}}"#
        ),
        EventDto::DamageCounterMoved {
            source: 210,
            target: 305,
            count: 2
        }
    );
}

/// a6: invalid_deck + deck_errors (kind タグ 7 種、optional なキーは無ければ出ない)。
#[test]
fn deserializes_invalid_deck_error() {
    let json = r#"{"type":"error","code":"invalid_deck","message":"deck rejected: ...","fatal":true,"deck_errors":[{"kind":"wrong_size","actual":59,"expected":60},{"kind":"duplicate_exceeded","slug":"ultra-ball","count":5,"name":"ハイパーボール","slugs":["ultra-ball"]},{"kind":"unknown_card","slug":"no-such"},{"kind":"zero_count","slug":"budew"},{"kind":"ace_spec_conflict","count":2},{"kind":"radiant_distinct_exceeded","distinct":1,"count":2},{"kind":"radiant_distinct_exceeded","distinct":2},{"kind":"unsupported_regulation","slug":"old-card","mark":"D"},{"kind":"duplicate_exceeded","slug":"ultra-ball","count":5}]}"#;
    let ServerMessage::Error(e) = server_roundtrip(json) else {
        panic!("expected error");
    };
    assert_eq!(e.code, ErrorCode::InvalidDeck);
    assert!(e.fatal);
    let errs = e.deck_errors.expect("deck_errors");
    assert_eq!(errs.len(), 9);
    assert_eq!(
        errs[5],
        DeckErrorDto::RadiantDistinctExceeded {
            distinct: 1,
            count: Some(2)
        }
    );
    assert_eq!(
        errs[8],
        DeckErrorDto::DuplicateExceeded {
            slug: "ultra-ball".to_string(),
            count: 5,
            name: String::new(),
            slugs: vec![],
        }
    );
}

/// a6: deck_errors の無い従来のエラーも読め、書くときはキーを出さない。
#[test]
fn error_without_deck_errors_is_unchanged() {
    let json = r#"{"type":"error","code":"illegal_action","message":"bad","related_request_id":"r-0050","fatal":false}"#;
    let ServerMessage::Error(e) = server_roundtrip(json) else {
        panic!("expected error");
    };
    assert_eq!(e.deck_errors, None);
    let old: ErrorMsg =
        serde_json::from_str(r#"{"code":"protocol_violation","message":"x"}"#).unwrap();
    assert_eq!(old.deck_errors, None);
    assert!(!old.fatal);
}

/// a7: use_attack の from_bench は legal_actions から読んで、そのまま送り返せる (落とさない)。
#[test]
fn use_attack_from_bench_survives_roundtrip() {
    let legal: Action =
        serde_json::from_str(r#"{"id":"use_attack","attack_index":0,"from_bench":214}"#).unwrap();
    assert_eq!(
        legal,
        Action::UseAttack {
            attack_index: 0,
            from_bench: Some(EntityId(214)),
        }
    );
    let resp = ClientMessage::Response(ResponseMsg {
        request_id: "r-0050".to_string(),
        action: legal,
    });
    assert_eq!(
        serde_json::to_string(&resp).unwrap(),
        r#"{"type":"response","request_id":"r-0050","action":{"id":"use_attack","attack_index":0,"from_bench":214}}"#
    );
    // from_bench の無い手は従来と同じバイト列。
    let plain = Action::UseAttack {
        attack_index: 1,
        from_bench: None,
    };
    assert_eq!(
        serde_json::to_string(&plain).unwrap(),
        r#"{"id":"use_attack","attack_index":1}"#
    );
}

/// b1: subscribe は display_name を decklist の後ろに載せる (フィールドの並びも上流と同じ)。
#[test]
fn serializes_subscribe_with_display_name() {
    let msg = ClientMessage::Subscribe(SubscribeMsg {
        room: "r1".to_string(),
        display_name: "my-bot".to_string(),
        ..Default::default()
    });
    assert_eq!(
        serde_json::to_string(&msg).unwrap(),
        r#"{"type":"subscribe","match_id":"","session_token":"","from_seq":0,"participant_id":"","auth_token":"","bucket":"","room":"r1","vs_bot":"","decklist":null,"display_name":"my-bot"}"#
    );
    // display_name の無い旧い JSON も読める。
    let old: ClientMessage = serde_json::from_str(
        r#"{"type":"subscribe","match_id":"","session_token":"","from_seq":0}"#,
    )
    .unwrap();
    let ClientMessage::Subscribe(s) = old else {
        panic!("expected subscribe");
    };
    assert!(s.display_name.is_empty());
}

/// b1': subscribe.agent (打ち手 = モデルの名前と版の自己申告、任意)。申告すれば display_name の後ろに
/// `{"name":..,"version":..}` で載り、未申告ならキーごと出ない (上流の `skip_serializing_if`)。
#[test]
fn serializes_subscribe_agent_only_when_declared() {
    use ptcg_dragapult_bots::wire::protocol::AgentInfo;
    let msg = ClientMessage::Subscribe(SubscribeMsg {
        room: "r1".to_string(),
        display_name: "my-bot".to_string(),
        agent: Some(Box::new(AgentInfo {
            name: "ppo-dragapult".to_string(),
            version: "2026-12-10.3".to_string(),
        })),
        ..Default::default()
    });
    assert_eq!(
        serde_json::to_string(&msg).unwrap(),
        r#"{"type":"subscribe","match_id":"","session_token":"","from_seq":0,"participant_id":"","auth_token":"","bucket":"","room":"r1","vs_bot":"","decklist":null,"display_name":"my-bot","agent":{"name":"ppo-dragapult","version":"2026-12-10.3"}}"#
    );
    // agent の無い JSON は None で読め、書き戻してもキーは出ない。
    let old: ClientMessage = serde_json::from_str(
        r#"{"type":"subscribe","match_id":"","session_token":"","from_seq":0}"#,
    )
    .unwrap();
    let ClientMessage::Subscribe(s) = &old else {
        panic!("expected subscribe");
    };
    assert_eq!(s.agent, None);
    assert!(serde_json::to_value(&old).unwrap().get("agent").is_none());
}

/// b2: choose_from_zone.units (エネルギーを個数で選ぶ)。
#[test]
fn deserializes_choose_from_zone_with_units() {
    let json = format!(
        r#"{{"type":"prompt","request_id":"p-1","parent_request_id":"r-1","resent":false,"kind":"choose_from_zone","zone":"deck","options":[{{"entity_id":210,"card":"ignition-energy"}},{{"entity_id":211,"card":"fire-energy"}}],"units":{{"required":2,"option_units":[3,1]}},"min":2,"max":2,"clock":{CLOCK}}}"#
    );
    let PromptDto::ChooseFromZone { units, .. } = prompt_kind(&json) else {
        panic!("expected choose_from_zone");
    };
    let units = units.expect("units");
    assert_eq!(
        units,
        EnergyUnitsDto {
            required: 2,
            option_units: vec![3, 1]
        }
    );
    assert!(units.accepts(&[210, 211], &[210]));
    assert!(units.accepts(&[210, 211], &[210, 211]));
    assert!(!units.accepts(&[210, 211], &[211]));
}

/// b2/b3: units / for_pokemon が無ければキーを出さない (上流 protocol.rs のテストと同じバイト列)。
#[test]
fn choose_from_zone_optional_keys_match_upstream_bytes() {
    let plain = PromptDto::ChooseFromZone {
        zone: "deck".to_string(),
        options: vec![EntityDto {
            entity_id: 1,
            card: None,
        }],
        units: None,
        for_pokemon: None,
    };
    assert_eq!(
        serde_json::to_string(&plain).unwrap(),
        r#"{"kind":"choose_from_zone","zone":"deck","options":[{"entity_id":1}]}"#
    );
    let with_pokemon = PromptDto::ChooseFromZone {
        zone: "deck".to_string(),
        options: vec![EntityDto {
            entity_id: 1,
            card: None,
        }],
        units: None,
        for_pokemon: Some(42),
    };
    let json = serde_json::to_string(&with_pokemon).unwrap();
    assert_eq!(
        json,
        r#"{"kind":"choose_from_zone","zone":"deck","options":[{"entity_id":1}],"for_pokemon":42}"#
    );
    assert_eq!(
        serde_json::from_str::<PromptDto>(&json).unwrap(),
        with_pokemon
    );
}

/// choose_one_branch.original_indices は分岐を絞ったときだけ載る (上流 protocol.rs のテストと同じバイト列)。
#[test]
fn choose_one_branch_original_indices_is_optional() {
    let narrowed = PromptDto::ChooseOneBranch {
        branch_count: 2,
        labels: vec!["やけど".to_string(), "こんらん".to_string()],
        original_indices: Some(vec![1, 2]),
    };
    let json = serde_json::to_string(&narrowed).unwrap();
    assert_eq!(
        json,
        r#"{"kind":"choose_one_branch","branch_count":2,"labels":["やけど","こんらん"],"original_indices":[1,2]}"#
    );
    assert_eq!(serde_json::from_str::<PromptDto>(&json).unwrap(), narrowed);
    let plain = PromptDto::ChooseOneBranch {
        branch_count: 2,
        labels: vec![],
        original_indices: None,
    };
    let json = serde_json::to_string(&plain).unwrap();
    assert_eq!(
        json,
        r#"{"kind":"choose_one_branch","branch_count":2,"labels":[]}"#
    );
    assert_eq!(serde_json::from_str::<PromptDto>(&json).unwrap(), plain);
}

/// b4: tool_attached_extra (2 枚目のどうぐ) と、c4 のオモテのサイドの card / c2 の phase "end_of_turn"。
#[test]
fn deserializes_state_with_new_fields() {
    let json = format!(
        r#"{{"type":"request","request_id":"r-9","resent":false,"state":{{"turn":7,"phase":"end_of_turn","active_player":"me","me":{{"active":{{"entity_id":210,"card":"rotom-ex","stage":"basic","evolution_stack":[],"hp_max":190,"damage":0,"energy_attached":[],"tool_attached":{{"entity_id":233,"card":"hero-s-cape"}},"tool_attached_extra":{{"entity_id":234,"card":"bravery-charm"}},"status_conditions":[],"abilities_used_this_turn":[],"is_terastallized":false,"turn_in_play":3}},"bench":[],"hand":[],"deck_size":30,"discard":[],"lost_zone":[],"prizes":[{{"entity_id":505,"card":"pikachu-ex"}},{{"entity_id":506}}],"energy_attached_this_turn":true,"supporter_played_this_turn":false,"mulligan_count":0,"had_ko_last_turn":false}},"opp":{{"bench":[],"hand":[{{"entity_id":99}}],"deck_size":30,"discard":[],"lost_zone":[],"prizes":[],"energy_attached_this_turn":false,"supporter_played_this_turn":false,"mulligan_count":0,"had_ko_last_turn":false}}}},"legal_actions":[{{"id":"end_turn"}}],"clock":{CLOCK}}}"#
    );
    let ServerMessage::Request(req) = server_roundtrip(&json) else {
        panic!("expected request");
    };
    assert_eq!(req.state.phase, "end_of_turn");
    let active = req.state.me.active.as_ref().unwrap();
    assert_eq!(
        active
            .tool_attached_extra
            .as_ref()
            .and_then(|t| t.card.as_deref()),
        Some("bravery-charm")
    );
    assert_eq!(req.state.me.prizes[0].card.as_deref(), Some("pikachu-ex"));
    assert!(req.state.me.prizes[1].card.is_none());
}

/// b5: evolve.origin (snake_case、無ければキーなし)。上流 event_dto.rs のテストと同じ形。
#[test]
fn evolve_origin_is_snake_case_and_optional() {
    for (origin, wire) in [
        (EvolveOrigin::HandAction, "hand_action"),
        (EvolveOrigin::HandEffect, "hand_effect"),
        (EvolveOrigin::DeckEffect, "deck_effect"),
    ] {
        let ev = EventDto::Evolve {
            player: WirePlayerId::P1,
            from: 1,
            to: 2,
            origin: Some(origin),
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["kind"], "evolve");
        assert_eq!(v["data"]["origin"], wire);
    }
    let none = EventDto::Evolve {
        player: WirePlayerId::P1,
        from: 1,
        to: 2,
        origin: None,
    };
    assert_eq!(
        serde_json::to_string(&none).unwrap(),
        r#"{"kind":"evolve","data":{"player":"p1","from":1,"to":2}}"#
    );
    assert_eq!(
        event_of(
            r#"{"type":"event","seq":5,"actor":"me","timestamp_unix_ms":0,"replayed":false,"kind":"evolve","data":{"player":"p1","from":210,"to":250,"origin":"hand_effect"}}"#
        ),
        EventDto::Evolve {
            player: WirePlayerId::P1,
            from: 210,
            to: 250,
            origin: Some(EvolveOrigin::HandEffect),
        }
    );
}

/// b6: declare_attack.from_bench (あるときだけキーを出す)。
#[test]
fn declare_attack_from_bench_is_optional() {
    assert_eq!(
        event_of(
            r#"{"type":"event","seq":6,"actor":"opp","timestamp_unix_ms":0,"replayed":false,"kind":"declare_attack","data":{"player":"p1","entity":210,"attack_index":0,"from_bench":214}}"#
        ),
        EventDto::DeclareAttack {
            player: WirePlayerId::P1,
            entity: 210,
            attack_index: 0,
            from_bench: Some(214),
        }
    );
    let none = EventDto::DeclareAttack {
        player: WirePlayerId::P1,
        entity: 5,
        attack_index: 0,
        from_bench: None,
    };
    assert_eq!(
        serde_json::to_string(&none).unwrap(),
        r#"{"kind":"declare_attack","data":{"player":"p1","entity":5,"attack_index":0}}"#
    );
}

/// c9: internal{name} は知らない名前でも読める。c11: 内部エラーの game_end は winner なし。
#[test]
fn deserializes_internal_names_and_internal_error_game_end() {
    for name in [
        "hand_concealed",
        "pokemon_card_replaced",
        "choice_received",
        "a_name_added_later",
    ] {
        let json = format!(
            r#"{{"type":"event","seq":1,"actor":"system","timestamp_unix_ms":0,"replayed":false,"kind":"internal","data":{{"name":"{name}"}}}}"#
        );
        assert_eq!(
            event_of(&json),
            EventDto::Internal {
                name: name.to_string()
            }
        );
    }
    assert_eq!(
        event_of(
            r#"{"type":"event","seq":99,"actor":"system","timestamp_unix_ms":0,"replayed":false,"kind":"game_end","data":{"reason":"InternalError"}}"#
        ),
        EventDto::GameEnd {
            winner: None,
            reason: "InternalError".to_string(),
        }
    );
}

/// c1 / c3 / c7: 形は従来どおり (複数選択の choose_target_pokemon / 番の外の select_ability_order /
/// min 0 の pick_attack_to_copy)。
#[test]
fn deserializes_prompts_whose_meaning_changed() {
    let target = format!(
        r#"{{"type":"prompt","request_id":"p-2","parent_request_id":"","resent":false,"kind":"choose_target_pokemon","targets":[11,12,13],"min":2,"max":2,"clock":{CLOCK}}}"#
    );
    assert!(matches!(
        prompt_kind(&target),
        PromptDto::ChooseTargetPokemon { .. }
    ));
    let order = format!(
        r#"{{"type":"prompt","request_id":"p-3","parent_request_id":"","resent":false,"kind":"select_ability_order","entries":[21,22],"min":2,"max":2,"clock":{CLOCK}}}"#
    );
    assert!(matches!(
        prompt_kind(&order),
        PromptDto::SelectAbilityOrder { .. }
    ));
    let copy = format!(
        r#"{{"type":"prompt","request_id":"p-4","parent_request_id":"r-3","resent":false,"kind":"pick_attack_to_copy","candidates":[[31,["ワザA","ワザB"]]],"min":0,"max":1,"clock":{CLOCK}}}"#
    );
    assert!(matches!(
        prompt_kind(&copy),
        PromptDto::PickAttackToCopy { .. }
    ));
}
