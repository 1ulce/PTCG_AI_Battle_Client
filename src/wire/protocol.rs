//! プロトコル §4 の wire メッセージ DTO。
//!
//! 本体 `engine-runtime::protocol` を engine 非依存で写経。サーバ → AI は [`ServerMessage`]、
//! AI → サーバは [`ClientMessage`]。JSON 上は `"type"` フィールドで識別される
//! (`#[serde(tag = "type", rename_all = "snake_case")]`)。

use serde::{Deserialize, Serialize};

use crate::wire::action::ActionDto;
use crate::wire::event::EventDto;
use crate::wire::state::{EntityDto, StateDto};

/// プロトコルバージョン (Semantic Versioning。上流の `PROTOCOL_VERSION` と同じ値)。
pub const PROTOCOL_VERSION: &str = "1.1.0";

/// サーバの `protocol_version` が、このクライアントと同じメジャー版か (メジャー版が違えば互換が壊れている)。
#[must_use]
pub fn same_major_version(server_version: &str) -> bool {
    let major = |v: &str| v.split('.').next().unwrap_or_default().trim().to_string();
    major(server_version) == major(PROTOCOL_VERSION)
}

// ============================================================================
// 共通サブ型
// ============================================================================

/// 視点識別子。`"me"` / `"opp"` / `"system"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireActor {
    Me,
    Opp,
    System,
}

/// プレイヤー識別子 (subscribed.your_player 用)。`"p1"` / `"p2"`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WirePlayer {
    P1,
    P2,
}

/// 時計スナップショット (protocol §7.2)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockSnapshot {
    /// 自分の**総持ち時間の残り** (ms)。
    pub my_remaining_ms: u64,
    /// 相手の総持ち時間の残り (ms)。
    pub opp_remaining_ms: u64,
    pub running_for: WireClockOwner,
    /// `running_for == Me` のときの**この応答の実効締切** (絶対 unix ms)。
    /// `now + min(総残り, 1手上限)` を反映するので、総残りより手前になりうる
    /// (例: 全体10分でも1手30秒上限なら `now + 30s`)。この時刻までに応答しないと時間切れ負け。
    /// 無制限なら省略 (None)。`my_deadline_unix_ms - 今の時刻` = この手に使える残り時間。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub my_deadline_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireClockOwner {
    Me,
    Opp,
    None,
}

/// タイムコントロール設定 (subscribed メッセージで AI に通知)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeControl {
    pub kind: TimeControlKind,
    pub main_ms: u64,
    #[serde(default)]
    pub increment_ms: u64,
    #[serde(default)]
    pub byoyomi_ms: u64,
    #[serde(default)]
    pub hard_per_response_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeControlKind {
    SuddenDeath,
    Increment,
    Byoyomi,
    Correspondence,
}

impl Default for TimeControl {
    fn default() -> Self {
        Self {
            kind: TimeControlKind::Correspondence,
            main_ms: 0,
            increment_ms: 0,
            byoyomi_ms: 0,
            hard_per_response_ms: 60_000,
        }
    }
}

/// 相手 AI の表示情報 (subscribed メッセージ用)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpponentInfo {
    pub ai_id: String,
    pub display_name: String,
}

// ============================================================================
// ServerMessage
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum ServerMessage {
    Subscribed(SubscribedMsg),
    Event(EventMsg),
    Request(RequestMsg),
    Prompt(PromptMsg),
    Ping(PingMsg),
    Error(ErrorMsg),
    /// 選択肢の問い合わせ ([`ClientMessage::OptionsQuery`]) の結果。
    OptionsResult(OptionsResultMsg),
}

/// 選択肢の問い合わせの結果 (`options_result`)。`result` の形は `docs/protocol.md` の
/// 「Options query」(上流 engine-env の `QueryOutcome`。ここでは中身を解釈しない JSON で運ぶ)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionsResultMsg {
    /// 問い合わせに付けた番号 (そのまま返る)。
    pub query_id: String,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribedMsg {
    pub protocol_version: String,
    pub match_id: String,
    pub your_player: WirePlayer,
    pub server_current_seq: u64,
    pub opponent: OpponentInfo,
    pub time_control: TimeControl,
    /// 再接続用セッショントークン (protocol §5.2)。旧クライアント互換のため `#[serde(default)]`。
    #[serde(default)]
    pub session_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventMsg {
    pub seq: u64,
    pub actor: WireActor,
    pub timestamp_unix_ms: u64,
    pub replayed: bool,
    #[serde(flatten)]
    pub event: EventDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestMsg {
    pub request_id: String,
    pub resent: bool,
    pub state: StateDto,
    pub legal_actions: Vec<ActionDto>,
    pub clock: ClockSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptMsg {
    pub request_id: String,
    pub parent_request_id: String,
    pub resent: bool,
    #[serde(flatten)]
    pub kind: PromptDto,
    pub min: u8,
    pub max: u8,
    /// prompt 時点の視点固有マスク state (protocol §8)。旧クライアント互換のため optional。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<StateDto>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shuffle_after: bool,
    pub clock: ClockSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingMsg {
    pub server_current_seq: u64,
    pub server_time_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorMsg {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_request_id: Option<String>,
    #[serde(default)]
    pub fatal: bool,
    /// デッキ拒否 (`code == InvalidDeck`) 時の機械可読な理由リスト。人間向けの `message` と
    /// 併存する。それ以外のエラーでは `None` (後方互換: `skip_serializing_if` で JSON に出ない)。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck_errors: Option<Vec<DeckErrorDto>>,
    /// 選択肢の問い合わせへのエラー (`code` が `invalid_query` / `query_rejected` / `query_timeout` /
    /// `query_unavailable`) のときの、問い合わせの番号。それ以外のエラーでは `None` (JSON に出ない)。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_id: Option<String>,
    /// 選択肢の問い合わせを断った機械で読める理由 (`kind` で種類を分ける。形は `docs/protocol.md`)。
    /// 人間向けの `message` と併存する。それ以外のエラーでは `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_error: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    IllegalAction,
    IllegalChoice,
    UnknownRequestId,
    FromSeqTooLarge,
    InvalidSessionToken,
    ProtocolViolation,
    InternalError,
    /// 持参デッキが検証で拒否された (詳細は [`ErrorMsg::deck_errors`])。
    InvalidDeck,
    /// 選択肢の問い合わせの形が読めない・盤面が矛盾する (詳細は [`ErrorMsg::query_error`])。
    InvalidQuery,
    /// 選択肢の問い合わせの行動・答え・コインが通らない / エンジンの進行が失敗した
    /// (詳細は [`ErrorMsg::query_error`])。
    QueryRejected,
    /// 選択肢の問い合わせが時間の上限までに終わらなかった。
    QueryTimeout,
    /// 選択肢の問い合わせを受け付けていない (サーバの設定で無効・混み合っている)。
    QueryUnavailable,
}

/// デッキ拒否理由のワイヤ表現。カードは slug で表す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeckErrorDto {
    /// サーバのカード一覧に存在しない slug。
    UnknownCard { slug: String },
    /// 枚数 0 の行 (宣言ミス)。
    ZeroCount { slug: String },
    /// 総枚数が規定と一致しない。
    WrongSize { actual: u32, expected: u8 },
    /// 同じ名前のカードが合計で上限超過 (基本エネは例外)。名前で数えるので slug 違いの
    /// 再録は合算される。`count` は合算枚数、`slug` はその名前に該当した最初の slug
    /// (後方互換の代表値)、`name` はカード名、`slugs` は該当した全 slug (デッキ内の初出順)。
    /// `name` / `slugs` は optional 追加 (旧サーバは送らない)。
    DuplicateExceeded {
        slug: String,
        count: u8,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        slugs: Vec<String>,
    },
    /// ACE SPEC が複数枚。
    AceSpecConflict { count: u8 },
    /// かがやくポケモンが合計 2 枚以上 (「デッキに1枚しか入れられない」)。`distinct` は異なる
    /// かがやくカードの種類数、`count` (合計枚数) は optional 追加 (旧サーバは送らない)。
    RadiantDistinctExceeded {
        distinct: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u8>,
    },
    /// 許可されないレギュレーションマークのカード。
    UnsupportedRegulation { slug: String, mark: String },
}

// ============================================================================
// ClientMessage
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Subscribe(SubscribeMsg),
    Response(ResponseMsg),
    Choice(ChoiceMsg),
    Pong(PongMsg),
    Resync(ResyncMsg),
    /// 選択肢の問い合わせ (接続の最初のメッセージにすると、その接続は問い合わせ専用になる)。
    OptionsQuery(OptionsQueryMsg),
}

/// 選択肢の問い合わせ (`options_query`)。`input` の形は `docs/protocol.md` の「Options query」
/// ([`crate::query::QueryLog`] で、試合で受け取ったメッセージから組み立てられる)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionsQueryMsg {
    /// クライアントが付ける問い合わせの番号 (結果・エラーにそのまま返る)。
    pub query_id: String,
    pub input: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeMsg {
    pub match_id: String,
    pub session_token: String,
    pub from_seq: u64,
    /// ライブ ladder の登録アカウント ID。self-play / 再接続 / 旧クライアントは空。
    #[serde(default)]
    pub participant_id: String,
    /// 登録時に発行された認証トークン (平文)。
    #[serde(default)]
    pub auth_token: String,
    /// 入りたい待機列のキー。空ならサーバ既定バケット。
    #[serde(default)]
    pub bucket: String,
    /// プライベートルームID。同じ room を指定した 2 接続を確実にペアにする。
    #[serde(default)]
    pub room: String,
    /// 内蔵 bot 相手をリクエストする場合の bot 名 (空=なし)。
    #[serde(default)]
    pub vs_bot: String,
    /// 持参デッキ (BYO)。slug+枚数で registry 非依存。サーバが自分の registry で resolve する。
    #[serde(default)]
    pub decklist: Option<crate::deck::DeckList>,
    /// 表示用の名前 (web の「進行中の対戦」「直近結果」に出す。空ならサーバが intent から導出)。
    /// ladder は participant_id を使うので不要。旧クライアントは空 (`#[serde(default)]`)。
    #[serde(default)]
    pub display_name: String,
    /// 接続してきた打ち手 (モデル) の名前と版。クライアントの自己申告で、サーバは検証しない。
    /// ladder の試合の原本 (bot-match-original-v1) の `game.seats.{1,2}.agent` に入る。
    /// 未申告は None (書き出さない)。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // Box: ClientMessage の variant の大きさの差を抑える (clippy::large_enum_variant)。
    pub agent: Option<Box<AgentInfo>>,
}

/// 打ち手 (モデル) の名前と版 (`subscribe.agent`)。クライアントの自己申告。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    /// モデルの名前 (例: `ppo-dragapult`)。
    pub name: String,
    /// モデルの版 (例: 学習の世代やコミット)。
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseMsg {
    pub request_id: String,
    pub action: ActionDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceMsg {
    pub request_id: String,
    pub selected: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counts: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_index: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PongMsg {
    pub last_seen_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResyncMsg {
    pub missing_from: u64,
    pub missing_to: u64,
}

// ============================================================================
// PromptDto
// ============================================================================

/// `choose_from_zone` の個数の制約 (「エネルギーを `required` 個選ぶ」)。
///
/// 1 枚のエネルギーは 1 個から `option_units[i]` 個までのどれとしても数えられるので、`selected` が
/// 合法なのは `選んだ枚数 ≤ required ≤ Σ option_units[選んだ候補]` のとき (このとき prompt の
/// `min`/`max` は合法性の判定に使わない)。`min == max` には「その枚数ならどのカードを選んでも合法」な
/// 枚数が入るので、`units` を知らないクライアントが従来どおり `min..=max` 枚を選んでも合法になる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnergyUnitsDto {
    /// ちょうど何個ぶんを選ぶか。
    pub required: u32,
    /// `options[i]` が何個ぶんとしてはたらくか (`options` と同じ長さ・同じ順序)。
    pub option_units: Vec<u32>,
}

impl EnergyUnitsDto {
    /// 候補 `options` (entity_id) から選んだ `selected` が合法か
    /// (サーバと同じ規則: `選んだ枚数 ≤ required ≤ 個数の合計`)。
    #[must_use]
    pub fn accepts(&self, options: &[u32], selected: &[u32]) -> bool {
        let cards = u32::try_from(selected.len()).unwrap_or(u32::MAX);
        let total = selected.iter().fold(0u32, |acc, e| {
            let units = options
                .iter()
                .position(|o| o == e)
                .and_then(|i| self.option_units.get(i).copied())
                .unwrap_or(1);
            acc.saturating_add(units)
        });
        cards <= self.required && self.required <= total
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptDto {
    /// ゾーン (主に自分の山札) から候補を選ぶ。各候補は `EntityDto { entity_id, card }`。
    ///
    /// `units` は「エネルギーを N 個トラッシュする / つけ替える」prompt で、候補に 2 個ぶん以上
    /// としてはたらくエネルギーがあるときだけ付く ([`EnergyUnitsDto`])。無いときはキー自体が出ない。
    ///
    /// `for_pokemon` は「この選択がどのポケモンのためか」(場のポケモンの entity_id)。対象のポケモンを
    /// 1 匹ずつ順に選ばせる効果 (例: デルタギフト / あふれるねがい) でだけ付く。無いときはキー自体が出ない。
    ChooseFromZone {
        zone: String,
        options: Vec<EntityDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        units: Option<EnergyUnitsDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        for_pokemon: Option<u32>,
    },
    ChooseTargetPokemon {
        targets: Vec<u32>,
    },
    DistributeDamage {
        eligible: Vec<u32>,
        total: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        per_target_max: Option<u8>,
    },
    AttachEnergyTo {
        energy_options: Vec<u32>,
        pokemon_eligible: Vec<u32>,
    },
    DiscardFromAttached {
        eligible: Vec<u32>,
        kind_filter: String,
    },
    ReorderCards {
        cards: Vec<u32>,
        destination: String,
    },
    ReplaceActiveAfterKo {
        bench_options: Vec<u32>,
    },
    ChooseYesNo {
        prompt_text: String,
    },
    /// Setup: コイン勝者が先攻/後攻を選ぶ。応答は `yes` (true=自分が先攻)。
    ChooseFirstOrSecond,
    ChooseInitialActive {
        eligible: Vec<u32>,
    },
    PlaceInitialBench {
        eligible: Vec<u32>,
        bench_max: u8,
    },
    SelectAbilityOrder {
        entries: Vec<u32>,
    },
    /// 分岐を 1 つ選ぶ。応答 `branch_index` は出した選択肢の並びの番号 (0..branch_count)。
    ///
    /// `original_indices` は、出した選択肢ごとのカードに書かれた分岐の何番目か。トレーナーズ・特性の
    /// 「どちらかを選ぶ」で何も起きない分岐を出さなかったとき (出した並び ≠ 書かれた並び) だけ付く。
    /// 無いときはキー自体が出ず、出した並び = 書かれた並び。
    ChooseOneBranch {
        branch_count: u8,
        labels: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original_indices: Option<Vec<u8>>,
    },
    PeekAndReorder {
        peeked: Vec<u32>,
        destination: String,
    },
    AssignEnergyToTargets {
        energies: Vec<u32>,
        pokemon_eligible: Vec<u32>,
    },
    ChooseOpponentAttack {
        attack_count: u8,
        labels: Vec<String>,
    },
    /// おじゃまロボの「のぞむなら、選んだカードを相手に入れ替えさせる」。相手のサイド `prize`
    /// (オモテにした) と相手の手札 `hand` (自分に見せた) は効果が無作為に選び終えている。
    /// 応答: yes = 入れ替えるか (`selected` は空)。
    PrizeHandSwapChoice {
        prize: u32,
        hand: u32,
    },
    PickAmountFromEach {
        /// (source_entity, source の現在のカウンタ最大数)
        sources: Vec<(u32, u8)>,
        /// 合算先 entity
        dest: u32,
    },
    ChooseStatusToRemove {
        /// 対象 entity_id
        target: u32,
        /// 候補 status の名前
        statuses: Vec<String>,
    },
    /// 複数候補ポケからワザを 1 つ選んで借用。
    /// 応答: selected[0] = 選んだ pokemon entity / branch_index = その pokemon の
    /// attacks 内 index。`min: 0` (「のぞむなら」) のときは `selected` を空にして選ばないこともできる。
    PickAttackToCopy {
        /// (pokemon entity_id, ワザ名一覧) のペア群
        candidates: Vec<(u32, Vec<String>)>,
    },
    /// サイドを 1 枚とるときに、どれをとるかを選ぶ (とるサイドにオモテのカードがあるときだけ来る)。
    /// `face_up` はオモテのサイド (両者に公開済み、`card` 付き)、`face_down` はウラのサイドの枚数
    /// (ウラどうしは区別しないので entity_id は来ない)。
    /// 応答: `selected` にオモテのサイド 1 枚の entity_id を入れるとそれをとる。`selected` を空にすると
    /// ウラのサイドを 1 枚とる (`face_down > 0` のときだけ。そのとき `min` は 0)。`max` は 1。
    ChoosePrize {
        face_up: Vec<EntityDto>,
        face_down: u8,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(v: &T) {
        let json = serde_json::to_string(v).expect("serialize");
        let back: T = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(*v, back);
    }

    #[test]
    fn same_major_version_compares_only_the_major_part() {
        assert!(same_major_version("1.0.0"));
        assert!(same_major_version("1.4.2"));
        assert!(!same_major_version("0.1.0"));
        assert!(!same_major_version("2.0.0"));
    }

    #[test]
    fn server_subscribed_roundtrip() {
        let msg = ServerMessage::Subscribed(SubscribedMsg {
            protocol_version: PROTOCOL_VERSION.to_string(),
            match_id: "m-1".to_string(),
            your_player: WirePlayer::P1,
            server_current_seq: 0,
            opponent: OpponentInfo {
                ai_id: "ai-2".to_string(),
                display_name: "Bot 2".to_string(),
            },
            time_control: TimeControl::default(),
            session_token: "tok-abc".to_string(),
        });
        roundtrip(&msg);
    }

    #[test]
    fn client_subscribe_roundtrip() {
        let msg = ClientMessage::Subscribe(SubscribeMsg {
            match_id: "m-1".to_string(),
            session_token: "tok".to_string(),
            from_seq: 0,
            ..Default::default()
        });
        roundtrip(&msg);
    }

    #[test]
    fn client_choice_roundtrip() {
        let msg = ClientMessage::Choice(ChoiceMsg {
            request_id: "p-0001".to_string(),
            selected: vec![1, 2, 3],
            counts: vec![],
            yes: None,
            branch_index: None,
        });
        roundtrip(&msg);
    }

    #[test]
    fn prompt_dto_choose_from_zone_serializes_with_kind_tag() {
        let p = PromptDto::ChooseFromZone {
            zone: "my_deck".to_string(),
            options: vec![
                EntityDto {
                    entity_id: 1,
                    card: Some("budew".to_string()),
                },
                EntityDto {
                    entity_id: 2,
                    card: None,
                },
            ],
            units: None,
            for_pokemon: None,
        };
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["kind"], "choose_from_zone");
        assert_eq!(json["options"][0]["entity_id"], 1);
        assert_eq!(json["options"][0]["card"], "budew");
    }

    /// `EnergyUnitsDto::accepts` はサーバと同じ規則 (枚数 ≤ required ≤ 個数の合計)。
    #[test]
    fn energy_units_dto_accepts_matches_server_rule() {
        let u = EnergyUnitsDto {
            required: 2,
            option_units: vec![3, 1, 1],
        };
        let opts = [10, 11, 12];
        assert!(u.accepts(&opts, &[10]), "3 個ぶん 1 枚で 2 個");
        assert!(u.accepts(&opts, &[11, 12]), "基本 2 枚で 2 個");
        assert!(u.accepts(&opts, &[10, 11]));
        assert!(!u.accepts(&opts, &[11]), "不足");
        assert!(!u.accepts(&opts, &[10, 11, 12]), "払いすぎ");
    }

    #[test]
    fn type_tag_uses_snake_case() {
        let json = serde_json::to_value(ServerMessage::Ping(PingMsg {
            server_current_seq: 1,
            server_time_unix_ms: 1000,
        }))
        .unwrap();
        assert_eq!(json["type"], "ping");
    }

    #[test]
    fn error_code_serializes_snake_case() {
        let e = ErrorMsg {
            code: ErrorCode::IllegalAction,
            message: "bad".to_string(),
            related_request_id: Some("r-1".to_string()),
            fatal: false,
            deck_errors: None,
            query_id: None,
            query_error: None,
        };
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["code"], "illegal_action");
        assert!(json.get("deck_errors").is_none());
    }
}
