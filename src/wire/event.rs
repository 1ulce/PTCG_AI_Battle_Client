//! event ペイロード DTO (protocol §A.2)。
//!
//! 本体 `engine-runtime::event_dto::EventDto` の serde 形を engine 非依存で写経。
//! クライアントは event を**受信するだけ** (engine→wire 変換関数は本体側にしか無いので不要)。
//! 上流の全 variant を写すが、上流に新しい event が足されてもこのクライアントが止まらないよう、知らない
//! `kind` は [`EventDto::Unknown`] として読む (上流には無い、このクライアントだけの variant。中身は捨てる)。
//! bot のループが実際に分岐するのは `GameEnd` のみ。

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// event ペイロード。`EventMsg.event` に flatten される。
///
/// serde の形は上流と同じ (`remote = "Self"` で導出した関数を、下の `Serialize` / `Deserialize` が使う)。
/// 読むときだけ、知らない `kind` を [`EventDto::Unknown`] にする (serde の `other` は中身 `data` の
/// ある event を読めないため、自前で包む)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    remote = "Self",
    tag = "kind",
    content = "data",
    rename_all = "snake_case"
)]
pub enum EventDto {
    GameStart {
        p1_deck_size: u8,
        p2_deck_size: u8,
    },
    DecideFirstPlayer {
        result: WirePlayerId,
    },
    SetupComplete,
    GameEnd {
        #[serde(skip_serializing_if = "Option::is_none")]
        winner: Option<WirePlayerId>,
        reason: String,
    },
    DealInitialHand {
        player: WirePlayerId,
        entities: Vec<u32>,
    },
    Mulligan {
        player: WirePlayerId,
        count: u8,
    },
    PlaceActive {
        player: WirePlayerId,
        entity: u32,
    },
    PlaceBench {
        player: WirePlayerId,
        entity: u32,
        index: u8,
    },
    PlacePrizes {
        player: WirePlayerId,
        entities: Vec<u32>,
    },
    TurnStart {
        turn: u32,
        active_player: WirePlayerId,
    },
    DrawCard {
        player: WirePlayerId,
        entity: u32,
        deck_size_after: u32,
    },
    TurnEnd,
    Checkup,
    PlayItem {
        player: WirePlayerId,
        entity: u32,
        card: u32,
    },
    PlaySupporter {
        player: WirePlayerId,
        entity: u32,
        card: u32,
    },
    PlayStadium {
        player: WirePlayerId,
        entity: u32,
        card: u32,
    },
    AttachEnergy {
        player: WirePlayerId,
        energy: u32,
        to: u32,
    },
    AttachTool {
        player: WirePlayerId,
        tool: u32,
        to: u32,
    },
    Evolve {
        player: WirePlayerId,
        from: u32,
        to: u32,
        /// 進化の出どころ。後方互換のため optional (旧サーバは送らない)。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<EvolveOrigin>,
    },
    RetreatPokemon {
        player: WirePlayerId,
        from: u32,
        to_bench_index: u8,
    },
    UseAbility {
        player: WirePlayerId,
        entity: u32,
        ability_index: u8,
    },
    DeclareAttack {
        player: WirePlayerId,
        entity: u32,
        attack_index: u8,
        /// きおくのらせん (ミュウex) でベンチポケモンのワザを使ったとき、そのベンチポケモンの entity
        /// (`attack_index` はそのカードのワザの番号)。それ以外は無し (キーなし、後方互換)。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_bench: Option<u32>,
    },
    ApplyDamage {
        target: u32,
        amount: u16,
    },
    Healed {
        entity: u32,
        amount: u16,
    },
    /// 「きぜつせず、残りHPが「10」の状態で場に残る」効果で残った (がんばりハート / サバイブギプス 等。
    /// きぜつの処理の手順 2)。`removed` はとりのぞいたダメージ点 (回復ではない)。
    SurvivedKnockout {
        entity: u32,
        removed: u16,
    },
    DamageCounterMoved {
        source: u32,
        target: u32,
        count: u8,
    },
    KnockOut {
        entity: u32,
    },
    TakePrize {
        player: WirePlayerId,
        entity: u32,
    },
    ApplyStatus {
        entity: u32,
        status: String,
    },
    RemoveStatus {
        entity: u32,
        status: String,
    },
    CoinFlip {
        purpose: String,
        result: String,
    },
    /// エンジン内部の粗粒度通知 (デバッグ用)。`name` は今後も増えるので、知らない名前は読み飛ばす。
    Internal {
        name: String,
    },
    /// 再接続の再生フェーズ完了マーカー (meta event)。
    LiveCaughtUp,
    /// このクライアントが知らない event (上流で足された新しい種類)。上流には無い variant で、中身は捨てる。
    Unknown,
}

impl Serialize for EventDto {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for EventDto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match Self::deserialize(&value) {
            Ok(event) => Ok(event),
            // 知らない種類だけを Unknown にする (知っている種類の中身の誤りは、これまでどおり失敗にする)
            Err(e) if e.to_string().starts_with("unknown variant") => Ok(Self::Unknown),
            Err(e) => Err(serde::de::Error::custom(e)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WirePlayerId {
    P1,
    P2,
}

/// 進化の出どころ (`evolve.origin`)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvolveOrigin {
    /// 自分の番にプレイヤーが手札から出して進化させた (能動アクション)。
    HandAction,
    /// 効果で手札のカードをのせて進化させた (ふしぎなアメ等)。
    HandEffect,
    /// 効果で山札のカードをのせて進化させた。
    DeckEffect,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 知らない event は Unknown として読む (上流に event が足されても試合が止まらない)。
    #[test]
    fn unknown_event_kind_is_read_as_unknown() {
        let with_data: EventDto =
            serde_json::from_str(r#"{"kind":"brand_new_event","data":{"x":1}}"#).unwrap();
        assert_eq!(with_data, EventDto::Unknown);
        let without: EventDto = serde_json::from_str(r#"{"kind":"brand_new_event"}"#).unwrap();
        assert_eq!(without, EventDto::Unknown);
        let msg: crate::wire::protocol::ServerMessage = serde_json::from_str(
            r#"{"type":"event","seq":3,"actor":"system","timestamp_unix_ms":0,"replayed":false,"kind":"brand_new_event","data":{"x":1}}"#,
        )
        .unwrap();
        assert!(
            matches!(msg, crate::wire::protocol::ServerMessage::Event(e) if e.event == EventDto::Unknown)
        );
        // 知っている種類の中身の誤りは、これまでどおり失敗
        assert!(
            serde_json::from_str::<EventDto>(r#"{"kind":"knock_out","data":{"x":1}}"#).is_err()
        );
    }

    #[test]
    fn game_start_serializes_with_kind_tag() {
        let dto = EventDto::GameStart {
            p1_deck_size: 60,
            p2_deck_size: 60,
        };
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["kind"], "game_start");
        assert_eq!(json["data"]["p1_deck_size"], 60);
    }

    #[test]
    fn game_end_roundtrip() {
        let dto = EventDto::GameEnd {
            winner: Some(WirePlayerId::P1),
            reason: "prize_taken".to_string(),
        };
        let json = serde_json::to_string(&dto).unwrap();
        let back: EventDto = serde_json::from_str(&json).unwrap();
        assert_eq!(dto, back);
    }

    #[test]
    fn turn_end_no_data() {
        let dto = EventDto::TurnEnd;
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["kind"], "turn_end");
    }

    #[test]
    fn live_caught_up_serializes_kind_only() {
        let dto = EventDto::LiveCaughtUp;
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["kind"], "live_caught_up");
    }
}
