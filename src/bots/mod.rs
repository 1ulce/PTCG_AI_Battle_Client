//! Dragapult ex 参照 BOT の方策モジュール (engine 非依存)。
//!
//! サーバとは protocol JSON ([`crate::wire`]) だけでやり取りし、カード事実は
//! [`crate::cards::CardFacts`] から引く。各 bot は [`BotPolicy`] を実装する。
//!
//! ## bot の足し方
//!
//! 1. `src/bots/<name>.rs` に [`BotPolicy`] を実装した struct を 1 つ書く
//! 2. [`build`] と [`available`] のレジストリに 1 行ずつ登録する
//!
//! ## 現状の bot
//!
//! - [`random::RandomPolicy`] (`"random"`) — 合法手・選択肢から一様ランダム
//! - [`dragapult_takeuchi::DragapultTakeuchiBot`] (`"dragapult-takeuchi"`) — `decks/dragapult-ex.yaml`
//!   固定戦略・クチート竹内版 (仕様: `docs/bots/dragapult-ex.takeuchi.machine.md`)
//! - [`dragapult_yopifutto::DragapultYopifuttoBot`] (`"dragapult-yopifutto"`) — `decks/dragapult-ex.yaml`
//!   固定戦略・よぴふっと博士版 (仕様: `docs/bots/dragapult-ex.yopifutto.machine.md`)

use crate::cards::CardFacts;
use crate::transport::TransportError;
use crate::wire::action::ActionDto;
use crate::wire::protocol::{PromptMsg, RequestMsg};
use crate::wire::state::{EntityDto, StateDto};

use rand::Rng;
use rand_chacha::ChaCha20Rng;

pub mod dragapult_takeuchi;
pub mod dragapult_yopifutto;
pub mod random;

pub use dragapult_takeuchi::DragapultTakeuchiBot;
pub use dragapult_yopifutto::DragapultYopifuttoBot;
pub use random::RandomPolicy;

/// prompt への応答に必要な構成要素 (`ChoiceMsg` に組み立てる素材)。
pub struct PromptChoice {
    pub selected: Vec<u32>,
    pub counts: Vec<u8>,
    pub yes: Option<bool>,
    pub branch_index: Option<u8>,
}

/// 内蔵 BOT の意思決定インターフェース。
///
/// `AiTransport` (ptcg-cli) が受信した Request/Prompt をこの trait に委譲して応答を作る。
///
/// `Send` を要求する: serve の `--vs-bot` モードでは `Box<dyn BotPolicy>` を対戦スレッドへ
/// move するため (各 bot 実装は `CardRegistry` 等の Send なフィールドしか持たない)。
pub trait BotPolicy: Send {
    /// 自分の番の能動アクションを 1 つ選ぶ。
    ///
    /// # Errors
    /// 合法手が空のとき [`TransportError::Unexpected`]。
    fn choose_action(
        &mut self,
        req: &RequestMsg,
        rng: &mut ChaCha20Rng,
    ) -> Result<ActionDto, TransportError>;

    /// 解決中の prompt に応答する。
    fn choose_prompt(&mut self, p: &PromptMsg, rng: &mut ChaCha20Rng) -> PromptChoice;
}

/// ペルソナ bot の「直前に出したカード」の記録 (直後の prompt でカード別に応答するため)。
///
/// おくのてキャッチ (ニャースexの誘発 yes/no) に yes と答えるのは、記録 1 回につき 1 回だけ
/// ([`Self::okunote_yes_available`] → [`Self::mark_okunote_yes_given`])。記録が消費されずに残って
/// いても、別の yes/no (別の「のぞむなら」等) にまで yes と答えないようにする。記録を変える
/// ([`Self::set`]) か取り出す ([`Self::take`]) と、yes の権利も新しくなる / 消える。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingSearch {
    source: Option<String>,
    okunote_yes_given: bool,
}

impl PendingSearch {
    /// 記録を置き換える (おくのてキャッチの yes の権利も新しくする)。
    pub fn set(&mut self, source: Option<String>) {
        self.source = source;
        self.okunote_yes_given = false;
    }

    /// 記録を取り出す (直後の ChooseFromZone で消費)。
    pub fn take(&mut self) -> Option<String> {
        self.okunote_yes_given = false;
        self.source.take()
    }

    #[must_use]
    pub fn as_deref(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// この記録でまだおくのてキャッチの yes/no に答えていないか。
    #[must_use]
    pub fn okunote_yes_available(&self) -> bool {
        okunote_pending(self.source.as_deref()) && !self.okunote_yes_given
    }

    /// おくのてキャッチの yes/no に yes と答えた (この記録では 2 回目を答えない)。
    pub fn mark_okunote_yes_given(&mut self) {
        self.okunote_yes_given = true;
    }

    /// ニャースexを出したアクションが終わった (次のアクションを選ぶ): おくのてキャッチの yes/no はそのアクションの
    /// 中でしか出ないので、yes と答える権利を消す。wire の prompt は出所を持たないので、残すとあとの別のカードの
    /// yes/no (相手のマチスの取引の「のぞむか」等) を おくのてキャッチ と取り違える。記録 (`source`) は残す。
    pub fn expire_okunote_yes(&mut self) {
        self.okunote_yes_given = true;
    }
}

/// 直前に出したカードがニャースex (おくのてキャッチの対象を決める `pending_search` が
/// `okunote` / `okunote-boss` / 出したカードの slug `meowth-ex`) か。ペルソナ bot は
/// ニャースexをベンチに出したら「おくのてキャッチ」(「1回使える」誘発 = yes/no) を使う。
#[must_use]
fn okunote_pending(pending_search: Option<&str>) -> bool {
    matches!(
        pending_search,
        Some("okunote" | "okunote-boss" | "meowth-ex")
    )
}

/// 利用可能な bot 名の一覧 (`--bot` のヘルプ・検証用)。
#[must_use]
pub fn available() -> &'static [&'static str] {
    &["random", "dragapult-takeuchi", "dragapult-yopifutto"]
}

/// 名前から bot を構築する。
///
/// `cards` はカード事実 (ex 判定・ワザ index) が必要な bot のために渡す
/// (必要な bot だけが内部で clone する。`random` は無視)。未知の名前なら `None`。
#[must_use]
pub fn build(name: &str, cards: &CardFacts) -> Option<Box<dyn BotPolicy>> {
    match name {
        "random" => Some(Box::new(RandomPolicy)),
        "dragapult-takeuchi" => Some(Box::new(DragapultTakeuchiBot::new(cards.clone()))),
        "dragapult-yopifutto" => Some(Box::new(DragapultYopifuttoBot::new(cards.clone()))),
        _ => None,
    }
}

/// `AssignEnergyToTargets` で、エネルギー `energy` をつけられる先 (`pokemon_eligible` の番号)。場のエネルギーの
/// つけ替え (delcatty-2 等) では、そのエネルギーがいまついているポケモンを除く: つけ替えではないので、サーバの
/// 検証がはじく (上流エンジンの `PromptKind::energy_targets` と同じ規則)。ホストは通信の問いに載らないので盤面
/// `state` から引く。盤面が無い (古いサーバ) か、エネルギーが場に無い (山札・手札から付ける) なら全部。
#[must_use]
pub fn energy_target_indices(
    energy: u32,
    pokemon_eligible: &[u32],
    state: Option<&StateDto>,
) -> Vec<u8> {
    let host = state.and_then(|s| {
        [&s.me, &s.opp]
            .into_iter()
            .flat_map(|v| v.active.iter().chain(v.bench.iter()))
            .find(|p| p.energy_attached.iter().any(|e| e.entity_id == energy))
            .map(|p| p.entity_id)
    });
    pokemon_eligible
        .iter()
        .enumerate()
        .filter(|(_, p)| Some(**p) != host)
        .filter_map(|(i, _)| u8::try_from(i).ok())
        .collect()
}

/// プールから `[min, max]` 枚をランダムに選ぶ (重複なし)。
///
/// ボール系サーチ・ベンチ配置など「N 枚選ぶ」prompt のランダム応答に使う汎用ヘルパー。
#[must_use]
pub fn pick_random_subset(rng: &mut ChaCha20Rng, pool: &[u32], min: u8, max: u8) -> Vec<u32> {
    if pool.is_empty() {
        return Vec::new();
    }
    let lo = usize::from(min).min(pool.len());
    let hi = usize::from(max).min(pool.len()).max(lo);
    let n = if hi == lo { lo } else { rng.gen_range(lo..=hi) };
    let mut indices: Vec<usize> = (0..pool.len()).collect();
    for i in 0..n {
        let j = rng.gen_range(i..indices.len());
        indices.swap(i, j);
    }
    indices.into_iter().take(n).map(|i| pool[i]).collect()
}

/// 「エネルギーを `units.required` 個選ぶ」choose_from_zone (`units` あり) に、個数の規則
/// (`選んだ枚数 ≤ required ≤ 選んだカードの個数の合計`) を満たす選択を無作為に作る。
///
/// 候補を無作為な順に並べ、個数の合計が `required` に届いたところで止める (届く直前までの合計は
/// `required` 未満で、1 枚は 1 個以上なので枚数は `required` 以下になる)。候補全体の個数の合計が
/// `required` 以上のときだけサーバはこの prompt を出す (それ以下ならすべて自動で選ばれる)。
#[must_use]
pub fn pick_random_energy_units(
    rng: &mut ChaCha20Rng,
    pool: &[u32],
    units: &crate::wire::protocol::EnergyUnitsDto,
) -> Vec<u32> {
    let mut indices: Vec<usize> = (0..pool.len()).collect();
    for i in 0..indices.len() {
        let j = rng.gen_range(i..indices.len());
        indices.swap(i, j);
    }
    let mut picked = Vec::new();
    let mut total = 0u32;
    for i in indices {
        if total >= units.required {
            break;
        }
        picked.push(pool[i]);
        total = total.saturating_add(units.option_units.get(i).copied().unwrap_or(1));
    }
    picked
}

// ============================================================================
// 盤面読みヘルパー (ペルソナ非依存、各 bot で共有)
// ============================================================================

/// 自分視点の場 (バトル場 + ベンチ) + 手札から entity の slug を引く。
#[must_use]
pub(crate) fn my_slug_of(state: &StateDto, entity_id: u32) -> Option<&str> {
    if let Some(a) = &state.me.active {
        if a.entity_id == entity_id {
            return a.card.as_deref();
        }
    }
    if let Some(b) = state.me.bench.iter().find(|b| b.entity_id == entity_id) {
        return b.card.as_deref();
    }
    state
        .me
        .hand
        .iter()
        .find(|e| e.entity_id == entity_id)
        .and_then(|e| e.card.as_deref())
}

/// 自分の何番目の手番か (turn は 1始まり・手番毎 +1 → ceil(turn/2))。
/// 1=最初の番 / 2=2番目の番 / ≥3=3番目以降。setup 中 (turn=0) は 0。両ペルソナ共通。
#[must_use]
pub(crate) fn my_turn_number(state: &StateDto) -> u32 {
    state.turn.div_ceil(2)
}

/// slug が「ルールを持つ (ex 等、サイド 2 枚)」ポケモンか (registry の `prize_value` で判定)。
/// 両ペルソナ共通 (registry に無い slug は false)。
#[must_use]
pub(crate) fn slug_is_ex(cards: &CardFacts, slug: &str) -> bool {
    cards.is_ex(slug)
}

/// 自分の場 (バトル場 + ベンチ) にある `slug` のポケモン数。
#[must_use]
pub(crate) fn count_in_play(state: &StateDto, slug: &str) -> usize {
    let active = usize::from(
        state
            .me
            .active
            .as_ref()
            .is_some_and(|p| p.card.as_deref() == Some(slug)),
    );
    let bench = state
        .me
        .bench
        .iter()
        .filter(|p| p.card.as_deref() == Some(slug))
        .count();
    active + bench
}

/// `PlayCard` アクションが指す手札カードの slug (それ以外のアクションは `None`)。
#[must_use]
pub(crate) fn play_card_slug<'a>(state: &'a StateDto, a: &ActionDto) -> Option<&'a str> {
    match a {
        ActionDto::PlayCard { entity_id, .. } => my_slug_of(state, entity_id.0),
        _ => None,
    }
}

/// `priority` の slug 順に `eligible` を走査し、最初に一致した entity を返す。
/// 優先表に無い候補しか無ければ先頭の eligible を返す (eligible 非空前提)。
#[must_use]
pub(crate) fn pick_by_slug_priority(
    state: &StateDto,
    eligible: &[u32],
    priority: &[&str],
) -> Option<u32> {
    for want in priority {
        for &eid in eligible {
            if my_slug_of(state, eid) == Some(*want) {
                return Some(eid);
            }
        }
    }
    eligible.first().copied()
}

/// 合法手の中から「ていさつしれい」(drakloak の起動特性) を探す。
///
/// drakloak の起動特性はていさつしれいのみのため、drakloak への `UseAbility` を
/// そのまま採用してよい (ability_index 不問)。両ペルソナ共通。
#[must_use]
pub(crate) fn find_recon_directive(state: &StateDto, legal: &[ActionDto]) -> Option<ActionDto> {
    legal
        .iter()
        .find(|a| {
            matches!(
                a,
                ActionDto::UseAbility { entity_id, .. }
                    if my_slug_of(state, entity_id.0) == Some("drakloak")
            )
        })
        .cloned()
}

/// `priority` 順に進化先 slug に一致する `PlayCard` を選ぶ。意思決定ポリシー (どの進化を
/// どの順で・dragapult-ex を含めるか) は各ペルソナが原文から導いた `priority` で渡す。
///
/// ドロンチ止め guard: `priority` に `dragapult-ex` が含まれる場合に限り、場に `dragapult-ex` が
/// いる間は `drakloak`→`dragapult-ex` 進化を保留する (priority に含めないペルソナでは無効)。
#[must_use]
pub(crate) fn find_evolution(
    state: &StateDto,
    legal: &[ActionDto],
    priority: &[&str],
) -> Option<ActionDto> {
    for want in priority {
        // ドロンチ止め: dragapult-ex が既に場にいるなら進化しない。
        if *want == "dragapult-ex" && count_in_play(state, "dragapult-ex") >= 1 {
            continue;
        }
        if let Some(a) = legal
            .iter()
            .find(|a| play_card_slug(state, a) == Some(*want))
        {
            return Some(a.clone());
        }
    }
    None
}

/// `priority` 順に、たね slug に一致する `PlayCard` を選ぶ。
#[must_use]
pub(crate) fn find_basic_placement(
    state: &StateDto,
    legal: &[ActionDto],
    priority: &[&str],
) -> Option<ActionDto> {
    for want in priority {
        if let Some(a) = legal
            .iter()
            .find(|a| play_card_slug(state, a) == Some(*want))
        {
            return Some(a.clone());
        }
    }
    None
}

/// 自分の手札にある `slug` の枚数。両ペルソナ共通。
#[must_use]
pub(crate) fn count_in_hand(state: &StateDto, slug: &str) -> usize {
    state
        .me
        .hand
        .iter()
        .filter(|e| e.card.as_deref() == Some(slug))
        .count()
}

/// `ChooseFromZone` が「手札トラッシュ cost」か (候補が全て自分の手札にある)。
/// engine は zone を deck 固定で返すため、候補の手札メンバーシップで判別する
/// (デッキ探索の候補は手札に無い)。両ペルソナ共通。
#[must_use]
pub(crate) fn is_hand_discard(p: &PromptMsg, options: &[EntityDto]) -> bool {
    let Some(state) = p.state.as_ref() else {
        return false;
    };
    if options.is_empty() {
        return false;
    }
    let hand: std::collections::HashSet<u32> = state.me.hand.iter().map(|e| e.entity_id).collect();
    options.iter().all(|o| hand.contains(&o.entity_id))
}

/// `slugs` を無作為順に並べ替える (原文がカテゴリ内の順を定めない箇所 = G1/G3b 用)。両ペルソナ共通。
#[must_use]
pub(crate) fn shuffle_strs(slugs: &[&'static str], rng: &mut ChaCha20Rng) -> Vec<&'static str> {
    use rand::seq::SliceRandom;
    let mut v: Vec<&'static str> = slugs.to_vec();
    v.shuffle(rng);
    v
}

/// デッキ探索候補 (`ChooseFromZone`) から、候補の `card` を見て `priority` 順に `max` 枚まで
/// 選ぶ。`min` に満たなければ残り候補で埋める (over/under 選択で illegal にしない)。両ペルソナ共通。
#[must_use]
pub(crate) fn pick_from_zone(
    options: &[EntityDto],
    priority: &[&str],
    min: u8,
    max: u8,
) -> PromptChoice {
    let max = usize::from(max);
    let mut selected: Vec<u32> = Vec::new();
    for want in priority {
        for o in options {
            if selected.len() >= max {
                break;
            }
            if o.card.as_deref() == Some(*want) && !selected.contains(&o.entity_id) {
                selected.push(o.entity_id);
            }
        }
    }
    // min を満たすよう残り候補で埋める (優先表に無いカードしか無い探索への保険)。
    if selected.len() < usize::from(min) {
        for o in options {
            if selected.len() >= usize::from(min) {
                break;
            }
            if !selected.contains(&o.entity_id) {
                selected.push(o.entity_id);
            }
        }
    }
    PromptChoice {
        selected,
        counts: vec![],
        yes: None,
        branch_index: None,
    }
}

// ============================================================================
// テスト用ヘルパー (crate 内共有)
// ============================================================================

#[cfg(test)]
pub(crate) mod testutil {
    use crate::wire::action::ActionDto;
    use crate::wire::protocol::{ClockSnapshot, PromptDto, PromptMsg, RequestMsg, WireClockOwner};
    use crate::wire::state::{EntityDto, PlayerView, PokemonInPlayDto, StateDto};
    use rand::SeedableRng;
    use rand_chacha::ChaCha20Rng;

    pub fn rng() -> ChaCha20Rng {
        ChaCha20Rng::from_seed([7u8; 32])
    }

    pub fn empty_player() -> PlayerView {
        PlayerView {
            active: None,
            bench: vec![],
            hand: vec![],
            deck_size: 60,
            discard: vec![],
            lost_zone: vec![],
            prizes: vec![],
            energy_attached_this_turn: false,
            supporter_played_this_turn: false,
            mulligan_count: 0,
            had_ko_last_turn: false,
        }
    }

    /// `(entity_id, slug)` 列から、その手札を持つ自分視点の `PlayerView` を作る。
    pub fn player_with_hand(hand: &[(u32, &str)]) -> PlayerView {
        let mut pv = empty_player();
        pv.hand = hand
            .iter()
            .map(|(id, slug)| EntityDto {
                entity_id: *id,
                card: Some((*slug).to_string()),
            })
            .collect();
        pv
    }

    /// `active_player` ("me"/"opp") と自分の `PlayerView` から `StateDto` を作る。
    pub fn state_with(active_player: &str, me: PlayerView) -> StateDto {
        StateDto {
            turn: 0,
            phase: "setup".to_string(),
            active_player: active_player.to_string(),
            stadium: None,
            me,
            opp: empty_player(),
        }
    }

    /// state を載せた prompt を作る (setup 選択のテスト用)。
    pub fn prompt_with_state(kind: PromptDto, state: StateDto) -> PromptMsg {
        let mut p = dummy_prompt(kind);
        p.state = Some(state);
        p
    }

    /// 場のポケモン 1 体の最小 DTO (slug 以外は既定値)。
    pub fn in_play(entity_id: u32, slug: &str) -> PokemonInPlayDto {
        PokemonInPlayDto {
            entity_id,
            card: Some(slug.to_string()),
            stage: "basic".to_string(),
            evolution_stack: vec![],
            hp_max: 60,
            damage: 0,
            energy_attached: vec![],
            tool_attached: None,
            tool_attached_extra: None,
            status_conditions: vec![],
            abilities_used_this_turn: vec![],
            is_terastallized: false,
            turn_in_play: 1,
        }
    }

    /// 任意 state + 合法手から `RequestMsg` を作る (choose_action のテスト用)。
    pub fn request_with(state: StateDto, legal: Vec<ActionDto>) -> RequestMsg {
        let mut req = dummy_request(legal);
        req.state = state;
        req
    }

    pub fn dummy_request(legal: Vec<ActionDto>) -> RequestMsg {
        RequestMsg {
            request_id: "r-1".to_string(),
            resent: false,
            state: StateDto {
                turn: 1,
                phase: "main".to_string(),
                active_player: "me".to_string(),
                stadium: None,
                me: empty_player(),
                opp: empty_player(),
            },
            legal_actions: legal,
            clock: clock(),
        }
    }

    /// 場のエネルギーを個数で選ぶ choose_from_zone: 候補 [10 = 3 個ぶん (イグニッション),
    /// 11 = 基本炎, 12 = 基本炎] から「2 個」(min = max = 2 は互換値)。
    pub fn energy_units_prompt() -> PromptMsg {
        let mut me = empty_player();
        let mut active = in_play(1, "camerupt");
        active.energy_attached = [
            (10, "ignition-energy"),
            (11, "fire-energy"),
            (12, "fire-energy"),
        ]
        .iter()
        .map(|(e, s)| EntityDto {
            entity_id: *e,
            card: Some((*s).to_string()),
        })
        .collect();
        me.active = Some(active);
        let mut p = prompt_with_state(
            PromptDto::ChooseFromZone {
                zone: "deck".to_string(),
                options: [
                    (10, "ignition-energy"),
                    (11, "fire-energy"),
                    (12, "fire-energy"),
                ]
                .iter()
                .map(|(e, s)| EntityDto {
                    entity_id: *e,
                    card: Some((*s).to_string()),
                })
                .collect(),
                units: Some(crate::wire::protocol::EnergyUnitsDto {
                    required: 2,
                    option_units: vec![3, 1, 1],
                }),
                for_pokemon: None,
            },
            state_with("me", me),
        );
        p.min = 2;
        p.max = 2;
        p
    }

    /// `energy_units_prompt` 等 (units あり) への選択が合法か (重複なし・候補内・個数の規則)。
    pub fn energy_units_choice_is_legal(p: &PromptMsg, selected: &[u32]) -> bool {
        let PromptDto::ChooseFromZone {
            options,
            units: Some(u),
            ..
        } = &p.kind
        else {
            return false;
        };
        let ids: Vec<u32> = options.iter().map(|o| o.entity_id).collect();
        let mut uniq = selected.to_vec();
        uniq.sort_unstable();
        uniq.dedup();
        uniq.len() == selected.len()
            && selected.iter().all(|s| ids.contains(s))
            && u.accepts(&ids, selected)
    }

    pub fn dummy_prompt(kind: PromptDto) -> PromptMsg {
        PromptMsg {
            request_id: "p-1".to_string(),
            parent_request_id: "r-1".to_string(),
            resent: false,
            kind,
            min: 0,
            max: 0,
            state: None,
            shuffle_after: false,
            clock: clock(),
        }
    }

    fn clock() -> ClockSnapshot {
        ClockSnapshot {
            my_remaining_ms: 0,
            opp_remaining_ms: 0,
            running_for: WireClockOwner::None,
            my_deadline_unix_ms: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::CardFacts;

    #[test]
    fn build_known_names_returns_some() {
        let reg = CardFacts::new();
        assert!(build("random", &reg).is_some());
        assert!(build("dragapult-takeuchi", &reg).is_some());
        assert!(build("dragapult-yopifutto", &reg).is_some());
    }

    #[test]
    fn build_unknown_name_returns_none() {
        let reg = CardFacts::new();
        assert!(build("nope", &reg).is_none());
    }

    #[test]
    fn available_lists_buildable_names() {
        let reg = CardFacts::new();
        for name in available() {
            assert!(build(name, &reg).is_some(), "{name} should build");
        }
    }

    #[test]
    fn pick_random_subset_in_range() {
        let mut rng = testutil::rng();
        let pool = vec![1, 2, 3, 4, 5];
        let v = pick_random_subset(&mut rng, &pool, 1, 3);
        assert!((1..=3).contains(&v.len()));
        for e in &v {
            assert!(pool.contains(e));
        }
    }

    #[test]
    fn pick_random_subset_empty_pool() {
        let mut rng = testutil::rng();
        let v = pick_random_subset(&mut rng, &[], 0, 3);
        assert!(v.is_empty());
    }

    #[test]
    fn my_turn_number_maps_turn_to_player_turn() {
        // turn は 1始まり・手番毎 +1 → ceil(turn/2)。1,2→1番目 / 3,4→2番目 / 5,6→3番目。
        use super::testutil::{empty_player, state_with};
        let mut s = state_with("me", empty_player());
        for (turn, expected) in [(0u32, 0u32), (1, 1), (2, 1), (3, 2), (4, 2), (5, 3), (6, 3)] {
            s.turn = turn;
            assert_eq!(my_turn_number(&s), expected, "turn={turn}");
        }
    }
}
