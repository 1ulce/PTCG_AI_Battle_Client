//! `RandomPolicy` — 合法手・選択肢から一様ランダムに選ぶベースライン bot。
//!
//! self-play の determinism はシード固定の `ChaCha20Rng` で担保される。他の bot が
//! 未実装の判断を委譲するフォールバック先でもある。

use crate::transport::TransportError;
use crate::wire::action::ActionDto;
use crate::wire::protocol::{PromptDto, PromptMsg, RequestMsg};

use rand::seq::SliceRandom;
use rand::Rng;
use rand_chacha::ChaCha20Rng;

use super::{
    energy_target_indices, pick_random_energy_units, pick_random_subset, BotPolicy, PromptChoice,
};

/// 一様ランダム方策。
pub struct RandomPolicy;

impl BotPolicy for RandomPolicy {
    fn choose_action(
        &mut self,
        req: &RequestMsg,
        rng: &mut ChaCha20Rng,
    ) -> Result<ActionDto, TransportError> {
        random_action(req, rng)
    }

    fn choose_prompt(&mut self, p: &PromptMsg, rng: &mut ChaCha20Rng) -> PromptChoice {
        random_prompt_choice(p, rng)
    }
}

/// 合法手から一様ランダムに 1 つ選ぶ。
///
/// # Errors
/// 合法手が空のとき [`TransportError::Unexpected`]。
pub fn random_action(req: &RequestMsg, rng: &mut ChaCha20Rng) -> Result<ActionDto, TransportError> {
    if req.legal_actions.is_empty() {
        return Err(TransportError::Unexpected("no legal actions".to_string()));
    }
    let idx = rng.gen_range(0..req.legal_actions.len());
    Ok(req.legal_actions[idx].clone())
}

/// prompt の種別ごとにランダムな応答素材を生成する。
#[allow(clippy::too_many_lines)]
pub fn random_prompt_choice(p: &PromptMsg, rng: &mut ChaCha20Rng) -> PromptChoice {
    let selected = match &p.kind {
        PromptDto::ChooseFromZone { options, units, .. } => {
            let ids: Vec<u32> = options.iter().map(|o| o.entity_id).collect();
            match units {
                // エネルギーを個数で選ぶ prompt: 個数の規則で無作為に選ぶ (min/max は互換値)
                Some(u) => pick_random_energy_units(rng, &ids, u),
                None => pick_random_subset(rng, &ids, p.min, p.max),
            }
        }
        PromptDto::ChooseTargetPokemon { targets } => {
            // 多くは単体 (min=max=1) だが、kyurem トライフロスト等は複数体選択
            // (num_targets:3 → min=max=3)。p.min/p.max を尊重して subset を選ぶ。
            pick_random_subset(rng, targets, p.min, p.max)
        }
        PromptDto::ChooseInitialActive { eligible } => {
            if eligible.is_empty() {
                vec![]
            } else {
                vec![eligible[rng.gen_range(0..eligible.len())]]
            }
        }
        PromptDto::PlaceInitialBench {
            eligible,
            bench_max,
        } => {
            let count = rng.gen_range(0..=usize::from(*bench_max).min(eligible.len()));
            let mut pool: Vec<u32> = eligible.clone();
            pool.truncate(count);
            pool
        }
        // とるサイド: オモテのそれぞれと「ウラのサイド」(あれば 1 つの選択肢) から無作為に 1 つ。
        // ウラを選ぶときは selected を空にする。
        PromptDto::ChoosePrize { face_up, face_down } => {
            let n = face_up.len() + usize::from(*face_down > 0);
            match face_up.get(rng.gen_range(0..n.max(1))) {
                Some(e) => vec![e.entity_id],
                None => vec![],
            }
        }
        PromptDto::ReplaceActiveAfterKo { bench_options } => {
            if bench_options.is_empty() {
                vec![]
            } else {
                vec![bench_options[rng.gen_range(0..bench_options.len())]]
            }
        }
        PromptDto::DistributeDamage {
            eligible, total, ..
        } => {
            let count = eligible.len().min(usize::from(*total));
            eligible.iter().take(count).copied().collect()
        }
        PromptDto::AttachEnergyTo {
            energy_options,
            pokemon_eligible,
        } => {
            let mut v = Vec::new();
            if !energy_options.is_empty() {
                v.push(energy_options[0]);
            }
            if !pokemon_eligible.is_empty() {
                v.push(pokemon_eligible[0]);
            }
            v
        }
        PromptDto::DiscardFromAttached { eligible, .. } => {
            if eligible.is_empty() {
                vec![]
            } else {
                vec![eligible[0]]
            }
        }
        PromptDto::ReorderCards { cards, .. } => cards.clone(),
        // 解決の順番 (ポケモンチェックの手順 2 の効果等) を無作為に並べる。
        PromptDto::SelectAbilityOrder { entries } => {
            let mut order = entries.clone();
            order.shuffle(rng);
            order
        }
        PromptDto::PickAttackToCopy { candidates } => {
            if candidates.is_empty() {
                vec![]
            } else {
                let (e, _) = &candidates[rng.gen_range(0..candidates.len())];
                vec![*e]
            }
        }
        PromptDto::ChooseYesNo { .. }
        | PromptDto::ChooseFirstOrSecond
        | PromptDto::PrizeHandSwapChoice { .. }
        | PromptDto::ChooseOneBranch { .. }
        | PromptDto::ChooseOpponentAttack { .. }
        | PromptDto::PickAmountFromEach { .. }
        | PromptDto::ChooseStatusToRemove { .. } => vec![],
        PromptDto::PeekAndReorder { peeked, .. } => peeked.clone(),
        // 候補のエネルギーから min..=max 枚を無作為に選ぶ (候補が上限より多いとき、全部選ぶと
        // 無効な選択になる: delibird ハッピープレゼント「3枚まで」に手札の基本エネ 4 枚以上)。
        // つける先が無いエネルギー (つける先がいない / 場のエネルギーのつけ替えで、つける先がいまのホストだけ) は
        // 選べない。
        PromptDto::AssignEnergyToTargets {
            energies,
            pokemon_eligible,
        } => {
            let assignable: Vec<u32> = energies
                .iter()
                .copied()
                .filter(|e| {
                    !energy_target_indices(*e, pokemon_eligible, p.state.as_ref()).is_empty()
                })
                .collect();
            pick_random_subset(rng, &assignable, p.min, p.max)
        }
    };

    let yes = if matches!(
        p.kind,
        PromptDto::ChooseYesNo { .. }
            | PromptDto::ChooseFirstOrSecond
            | PromptDto::PrizeHandSwapChoice { .. }
    ) {
        Some(rng.gen_bool(0.5))
    } else {
        None
    };

    let counts = match &p.kind {
        PromptDto::DistributeDamage { total, .. } => {
            let mut counts = vec![0u8; selected.len()];
            if !counts.is_empty() {
                counts[0] = *total;
            }
            counts
        }
        // 各 source から取る個数: 合計が min..=max の無作為な値になるよう、先頭の source から
        // 取れるだけ取る (counts は sources と同じ長さ。munkidori「ダメカンを3個まで選び」= 1〜3 個)。
        PromptDto::PickAmountFromEach { sources, .. } => {
            let available: u32 = sources.iter().map(|(_, n)| u32::from(*n)).sum();
            let hi = u32::from(p.max).min(available);
            let lo = u32::from(p.min).min(hi);
            let mut remaining = rng.gen_range(lo..=hi);
            sources
                .iter()
                .map(|(_, n)| {
                    let take = remaining.min(u32::from(*n));
                    remaining -= take;
                    u8::try_from(take).unwrap_or(u8::MAX)
                })
                .collect()
        }
        _ => vec![],
    };

    let branch_index = match &p.kind {
        PromptDto::ChooseOneBranch { branch_count, .. }
        | PromptDto::ChooseOpponentAttack {
            attack_count: branch_count,
            ..
        } => Some(rng.gen_range(0..*branch_count)),
        PromptDto::ChooseStatusToRemove { statuses, .. } => {
            let n = u8::try_from(statuses.len()).unwrap_or(u8::MAX).max(1);
            Some(rng.gen_range(0..n))
        }
        PromptDto::PickAttackToCopy { candidates } => selected.first().and_then(|entity| {
            candidates
                .iter()
                .find(|(e, _)| e == entity)
                .map(|(_, names)| {
                    let n = u8::try_from(names.len()).unwrap_or(u8::MAX).max(1);
                    rng.gen_range(0..n)
                })
        }),
        _ => None,
    };

    // AssignEnergyToTargets — counts[i] = そのエネルギーのつけ先のうち最初のもの (いまのホストを除く)
    let counts = if let PromptDto::AssignEnergyToTargets {
        pokemon_eligible, ..
    } = &p.kind
    {
        selected
            .iter()
            .map(|e| {
                energy_target_indices(*e, pokemon_eligible, p.state.as_ref())
                    .first()
                    .copied()
                    .unwrap_or(0)
            })
            .collect()
    } else {
        counts
    };

    PromptChoice {
        selected,
        counts,
        yes,
        branch_index,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{dummy_request, rng};
    use super::*;

    #[test]
    fn random_action_picks_a_legal_action() {
        let legal = vec![ActionDto::EndTurn, ActionDto::Concede];
        let mut r = rng();
        let a = random_action(&dummy_request(legal.clone()), &mut r).expect("legal");
        assert!(legal.contains(&a));
    }

    /// 個数で選ぶ choose_from_zone (`units` あり) には、個数の規則 (枚数 ≤ required ≤ 個数の合計)
    /// を満たす選択を返す。3 個ぶんのエネルギー 1 枚だけで済ませる選び方も出る。
    #[test]
    fn random_choose_from_zone_with_units_is_legal_and_uses_units() {
        use crate::wire::protocol::EnergyUnitsDto;
        use crate::wire::state::EntityDto;
        let units = EnergyUnitsDto {
            required: 2,
            option_units: vec![3, 1, 1],
        };
        let mut p = super::super::testutil::dummy_prompt(PromptDto::ChooseFromZone {
            zone: "deck".to_string(),
            options: [10, 11, 12]
                .iter()
                .map(|&e| EntityDto {
                    entity_id: e,
                    card: None,
                })
                .collect(),
            units: Some(units.clone()),
            for_pokemon: None,
        });
        p.min = 2;
        p.max = 2;
        let mut r = rng();
        let mut saw_single_card = false;
        for _ in 0..64 {
            let c = random_prompt_choice(&p, &mut r);
            assert!(
                units.accepts(&[10, 11, 12], &c.selected),
                "{:?}",
                c.selected
            );
            saw_single_card |= c.selected.len() == 1;
        }
        assert!(
            saw_single_card,
            "イグニッション 1 枚で 2 個を払う選択も出る"
        );
    }

    /// とるサイドの選択: オモテのどれか 1 枚か、ウラ (selected が空) を選ぶ。ウラが無ければ必ずオモテ。
    #[test]
    fn random_choose_prize_picks_a_face_up_one_or_face_down() {
        use crate::wire::state::EntityDto;
        let face_up: Vec<EntityDto> = [10, 11]
            .iter()
            .map(|&e| EntityDto {
                entity_id: e,
                card: None,
            })
            .collect();
        let mut p = super::super::testutil::dummy_prompt(PromptDto::ChoosePrize {
            face_up: face_up.clone(),
            face_down: 2,
        });
        p.min = 0;
        p.max = 1;
        let mut r = rng();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..64 {
            let c = random_prompt_choice(&p, &mut r);
            assert!(c.selected.len() <= 1);
            seen.insert(c.selected.first().copied());
        }
        assert_eq!(
            seen,
            [None, Some(10), Some(11)].into_iter().collect(),
            "オモテ 2 枚とウラのどれも出る"
        );
        let mut p = super::super::testutil::dummy_prompt(PromptDto::ChoosePrize {
            face_up,
            face_down: 0,
        });
        p.min = 1;
        p.max = 1;
        for _ in 0..16 {
            assert_eq!(
                random_prompt_choice(&p, &mut r).selected.len(),
                1,
                "ウラが無ければオモテを選ぶ"
            );
        }
    }

    /// AssignEnergyToTargets は min..=max 枚を選ぶ (候補を全部選ぶと上限超過で無効になり、サーバが
    /// 無効な選択を繰り返して InternalError になっていた: delibird「3枚まで」に基本エネ 4 枚以上)。
    #[test]
    fn random_assign_energy_respects_min_and_max() {
        let mut p = super::super::testutil::dummy_prompt(PromptDto::AssignEnergyToTargets {
            energies: vec![10, 11, 12, 13, 14],
            pokemon_eligible: vec![20, 21],
        });
        p.min = 0;
        p.max = 3;
        let mut r = rng();
        let mut sizes = std::collections::BTreeSet::new();
        for _ in 0..64 {
            let c = random_prompt_choice(&p, &mut r);
            assert!(c.selected.len() <= 3, "{:?}", c.selected);
            assert_eq!(c.counts.len(), c.selected.len());
            assert!(c.selected.iter().all(|e| (10..=14).contains(e)));
            sizes.insert(c.selected.len());
        }
        assert!(sizes.len() > 1, "枚数は無作為: {sizes:?}");
        p.kind = PromptDto::AssignEnergyToTargets {
            energies: vec![10, 11],
            pokemon_eligible: vec![],
        };
        assert!(
            random_prompt_choice(&p, &mut r).selected.is_empty(),
            "つける先がいなければ選ばない"
        );
    }

    /// 場のエネルギーのつけ替え (delcatty-2 等): エネルギーを、いまついているポケモン (盤面から分かる) には
    /// 割り当てない (サーバの検証ではじかれて選び直しになり、繰り返すと内部エラーの引き分け)。つける先が
    /// いまのホストしか無いエネルギーは選ばない。
    #[test]
    fn random_assign_energy_avoids_each_energys_current_host() {
        use super::super::testutil::{empty_player, in_play, prompt_with_state, state_with};
        use crate::wire::state::EntityDto;
        let energy = |id| EntityDto {
            entity_id: id,
            card: None,
        };
        // 20 (バトル場) に 10, 11、21 (ベンチ) に 12
        let mut active = in_play(20, "forretress-2");
        active.energy_attached = vec![energy(10), energy(11)];
        let mut bench = in_play(21, "pineco");
        bench.energy_attached = vec![energy(12)];
        let mut me = empty_player();
        me.active = Some(active);
        me.bench = vec![bench];
        let mut p = prompt_with_state(
            PromptDto::AssignEnergyToTargets {
                energies: vec![10, 11, 12],
                pokemon_eligible: vec![20, 21],
            },
            state_with("me", me.clone()),
        );
        p.min = 1;
        p.max = 3;
        let mut r = rng();
        for _ in 0..64 {
            let c = random_prompt_choice(&p, &mut r);
            assert!(
                !c.selected.is_empty() && c.selected.len() <= 3,
                "{:?}",
                c.selected
            );
            for (e, i) in c.selected.iter().zip(&c.counts) {
                let target = [20, 21][usize::from(*i)];
                let host = if *e == 12 { 21 } else { 20 };
                assert_ne!(
                    target, host,
                    "エネルギー {e} をいまのホストに割り当てない: {:?} {:?}",
                    c.selected, c.counts
                );
            }
        }
        // つける先がいまのホストしか無いエネルギーは選ばない
        let mut p = prompt_with_state(
            PromptDto::AssignEnergyToTargets {
                energies: vec![10, 12],
                pokemon_eligible: vec![20],
            },
            state_with("me", me),
        );
        p.min = 0;
        p.max = 2;
        for _ in 0..16 {
            let c = random_prompt_choice(&p, &mut r);
            assert!(c.selected.iter().all(|e| *e == 12), "{:?}", c.selected);
        }
    }

    /// PickAmountFromEach は sources と同じ長さの counts を返し、各 counts[i] は sources[i] の個数以下、
    /// 合計は min..=max (以前は counts が空で、どの prompt でも無効な選択になっていた。round 19 で
    /// munkidori「ダメカンを3個まで選び」がこの prompt を使う)。
    #[test]
    fn random_pick_amount_from_each_respects_bounds() {
        let mut p = super::super::testutil::dummy_prompt(PromptDto::PickAmountFromEach {
            sources: vec![(10, 2), (11, 5)],
            dest: 20,
        });
        p.min = 1;
        p.max = 3;
        let mut r = rng();
        let mut totals = std::collections::BTreeSet::new();
        for _ in 0..64 {
            let c = random_prompt_choice(&p, &mut r);
            assert_eq!(c.counts.len(), 2, "{:?}", c.counts);
            assert!(c.counts[0] <= 2 && c.counts[1] <= 5, "{:?}", c.counts);
            let total: u32 = c.counts.iter().map(|&n| u32::from(n)).sum();
            assert!((1..=3).contains(&total), "{:?}", c.counts);
            totals.insert(total);
        }
        assert!(totals.len() > 1, "個数は無作為: {totals:?}");
    }

    /// choose_target_pokemon は min..=max 匹を選ぶ (ベンチ超過トラッシュは min = max = 超過数で 2 匹以上)。
    #[test]
    fn random_choose_target_pokemon_respects_min_and_max() {
        let mut p = super::super::testutil::dummy_prompt(PromptDto::ChooseTargetPokemon {
            targets: vec![10, 11, 12, 13],
        });
        p.min = 2;
        p.max = 2;
        let mut r = rng();
        for _ in 0..32 {
            let c = random_prompt_choice(&p, &mut r);
            assert_eq!(c.selected.len(), 2, "{:?}", c.selected);
            assert_ne!(c.selected[0], c.selected[1]);
            assert!(c.selected.iter().all(|e| (10..=13).contains(e)));
        }
    }

    /// prize_hand_swap_choice は yes だけで答える (selected は空)。
    #[test]
    fn random_prize_hand_swap_answers_with_yes_only() {
        let p = super::super::testutil::dummy_prompt(PromptDto::PrizeHandSwapChoice {
            prize: 505,
            hand: 731,
        });
        let mut r = rng();
        let c = random_prompt_choice(&p, &mut r);
        assert!(c.selected.is_empty());
        assert!(c.yes.is_some());
        assert!(c.counts.is_empty());
        assert!(c.branch_index.is_none());
    }

    /// pick_attack_to_copy の min: 0 でも、ワザを 1 つ選ぶ応答 (いつでも合法) を返す。
    #[test]
    fn random_pick_attack_to_copy_picks_one_attack() {
        let mut p = super::super::testutil::dummy_prompt(PromptDto::PickAttackToCopy {
            candidates: vec![(7, vec!["a".to_string(), "b".to_string()])],
        });
        p.min = 0;
        p.max = 1;
        let mut r = rng();
        let c = random_prompt_choice(&p, &mut r);
        assert_eq!(c.selected, vec![7]);
        assert!(matches!(c.branch_index, Some(0 | 1)));
    }

    #[test]
    fn random_action_errors_on_empty_legal_set() {
        let mut r = rng();
        let err = random_action(&dummy_request(vec![]), &mut r).unwrap_err();
        assert!(matches!(err, TransportError::Unexpected(_)));
    }
}
