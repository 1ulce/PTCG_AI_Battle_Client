//! `connect` — Dragapult ex bot を WebSocket クライアントにしてリモート `serve` へ接続する。
//!
//! `wss://HOST/ai-battle/v1/connect` (TLS) または `ws://HOST:PORT` (平文) に繋ぎ、先頭 subscribe
//! を送ってから Request/Prompt を [`BotPolicy`](ptcg_dragapult_bots::bots::BotPolicy) で応答する。
//! `--games N` で N 局繰り返す (1 局 1 接続)。`--forever` で終わるたびに再接続し続ける
//! (ladder に潜り続ける用途。1 局のエラーはバックオフして再試行、Ctrl-C まで継続)。
//!
//! 各局のライフサイクルを stderr に要約表示する: 対戦相手の探索中 → 待機中 (経過秒) →
//! マッチ成立 (相手 / 自分の手番 / 待機時間) → 勝敗 (理由 / 対局時間 / 通算成績)。
//! 受信 event の逐次ダンプ (`[event] …`) は既定で抑止し、`--verbose` のときだけ出す
//! (棋譜 match.log / raw.jsonl には verbose 無しでも全 event が残る)。
//!
//! 1 局の途中で接続が切れた場合は、保持した `session_token` + `from_seq` で**同じ対局へ自動再接続**
//! する (サーバは欠落 event を `replayed=true`、保留中の request/prompt を `resent=true` で再送)。
//! サーバの非 fatal な `illegal_choice` のあとはサーバが同じ prompt を `resent: true` で送り直すので、
//! その prompt には bot ではなく `RandomPolicy` で答え、同じ不正な選択の繰り返しを避ける。
//! `illegal_action` はサーバがその場で `end_turn` に差し替えて進むので、再応答しない
//! (送ると次の問いへの応答と取り違えられる)。
//! (protocol §3 error / §4 subscribe を参照)
//!
//! ## 使い方
//!
//! ```text
//! connect --server wss://arena.ptcgtools.com (--room ID | --vs NAME | --participant-id ID --auth-token TOK) \
//!         --bot dragapult-takeuchi --deck decks/dragapult-ex.yaml [--games N] [--seed S] \
//!         [--name NAME] [--agent-name NAME --agent-version VER] [--cards-dir data/pokemon-card-data/cards]
//! ```
//!
//! intent (接続ごと、いずれか必須):
//! - `--room ID`   = プライベートルーム (同じ room の 2 人を確実にペア)
//! - `--vs NAME`   = サーバ内蔵 bot を相手にリクエスト
//! - `--participant-id ID --auth-token TOK [--bucket B]` = ladder (要 ladder サーバ)
//!
//! intent 無指定はサーバに拒否される (open = 相手無指定の先着ペアは廃止)。

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rand::SeedableRng;
use rand_chacha::ChaCha20Rng;

use ptcg_dragapult_bots::bots::{self, BotPolicy};
use ptcg_dragapult_bots::cards::CardFacts;
use ptcg_dragapult_bots::deck::DeckList;
use ptcg_dragapult_bots::transport::{TransportError, WsClient};
use ptcg_dragapult_bots::wire::event::{EventDto, WirePlayerId};
use ptcg_dragapult_bots::wire::protocol::{
    AgentInfo, ChoiceMsg, ClientMessage, DeckErrorDto, ErrorCode, ErrorMsg, PongMsg, PromptMsg,
    RequestMsg, ResponseMsg, ServerMessage, SubscribeMsg, WirePlayer,
};
use ptcg_dragapult_bots::wire::state::{PlayerView, PokemonInPlayDto, StateDto};

const DEFAULT_CARDS_DIR: &str = "data/pokemon-card-data/cards";
const DEFAULT_LOG_DIR: &str = "target/matches";
/// `--forever` でエラーが出たとき、次の再接続まで待つ時間 (サーバへの連打回避)。
const RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_secs(3);

/// 1 局の途中で切れたときの再接続リトライ上限と基本バックオフ (ms、試行回数で線形に伸ばす)。
/// 棋譜命名用の `SystemTime` と同様、接続管理専用で bot 判断や `rng` には一切渡さないため
/// シード固定の再現性には影響しない。
const RECONNECT_MAX_ATTEMPTS: u32 = 5;
const RECONNECT_BACKOFF_MS: u64 = 500;
/// マッチング待機中に `待機中… Ns` を出す間隔 (秒)。
const TICKER_INTERVAL_SECS: u64 = 15;

fn main() {
    if let Err(e) = run() {
        eprintln!("[connect] error: {e}");
        std::process::exit(1);
    }
}

/// コマンドライン引数をまとめた設定。
struct Config {
    server: String,
    bot: String,
    seed: u64,
    games: u32,
    forever: bool,
    /// `[event] seq=…` の逐次ダンプを stderr に出すか。既定 false (要点だけの要約表示)。
    verbose: bool,
    deck_path: Option<String>,
    cards_dir: String,
    log_dir: String,
    participant_id: String,
    auth_token: String,
    bucket: String,
    room: String,
    vs: String,
    /// web の「進行中の対戦」等に出す表示名 (subscribe.display_name)。`--name` 省略時は bot 名。
    name: String,
    /// 打ち手 (モデル) の名前と版の自己申告 (subscribe.agent、`--agent-name` / `--agent-version`)。
    agent: Option<AgentInfo>,
}

/// 接続先 (parse_ws_server の結果)。
struct Endpoint {
    host: String,
    port: u16,
    secure: bool,
}

// CLI のオーケストレーション本体 (引数検証 → ゲームループ → 要約表示) なので長くなる。
#[allow(clippy::too_many_lines)]
fn run() -> Result<(), String> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cfg) = parse_args(&argv)? else {
        return Ok(()); // --help を表示した
    };

    if !bots::available().contains(&cfg.bot.as_str()) {
        return Err(format!(
            "--bot must be one of {:?} (got {:?})",
            bots::available(),
            cfg.bot
        ));
    }
    // 相手無指定の自動マッチング (open) はサーバで廃止されたので、明示 intent を要求する。
    if cfg.vs.is_empty() && cfg.room.is_empty() && cfg.participant_id.is_empty() {
        return Err(
            "connect requires an intent: --room ID (private pair) / --vs NAME (built-in bot) / --participant-id ID --auth-token TOK (ladder)".to_string(),
        );
    }
    let (host, port, secure) = parse_ws_server(&cfg.server)?;
    let endpoint = Endpoint { host, port, secure };

    // カード事実 (ex 判定 / ワザ index) を pokemon-card-data から読む。
    let cards = CardFacts::load_from_dir(&cfg.cards_dir)
        .map_err(|e| format!("load card data from {}: {e}", cfg.cards_dir))?;

    // 持参デッキ (BYO)。subscribe にそのまま載せる (サーバが resolve する)。
    let decklist: Option<DeckList> = match cfg.deck_path.as_deref() {
        Some(p) => Some(DeckList::load(p).map_err(|e| format!("load deck {p}: {e}"))?),
        None => None,
    };

    let scheme = if endpoint.secure { "wss" } else { "ws" };
    let games_label = if cfg.forever {
        "forever".to_string()
    } else {
        cfg.games.to_string()
    };
    eprintln!(
        "[connect] {scheme}://{}:{}/ai-battle/v1/connect  bot={}  intent={}  games={games_label}",
        endpoint.host,
        endpoint.port,
        cfg.bot,
        intent_label(&cfg),
    );

    // 棋譜ディレクトリの命名用。日時は「保存場所の名前」だけに使い、bot 判断や乱数には一切渡さない
    // (シード固定の再現性は壊さない)。
    let run_stamp = utc_stamp();
    // --forever: ladder などに潜り続ける。1 局 1 接続なので、ループのたびに再 subscribe = 再マッチ。
    // 通常終了は即再キュー、エラー時のみ短いバックオフを挟んでサーバへの連打を避ける。
    let mut tally = Tally::default();
    // Instant は接続管理・表示専用で、bot 判断や rng には一切渡さない (再現性に影響しない)。
    let mut last_end: Option<Instant> = None;
    let mut game: u64 = 0;
    loop {
        if !cfg.forever && game >= u64::from(cfg.games) {
            break;
        }
        let game_seed = cfg.seed.wrapping_add(game);
        let match_dir = std::path::Path::new(&cfg.log_dir).join(format!(
            "{run_stamp}-{}-vs-{}-seed{game_seed}",
            sanitize(&cfg.bot),
            opp_label(&cfg)
        ));
        let mut logger = match MatchLogger::create(&match_dir) {
            Ok(l) => {
                eprintln!("[connect] logging to {}", match_dir.display());
                Some(l)
            }
            Err(e) => {
                eprintln!(
                    "[connect] warning: could not open log dir {}: {e}",
                    match_dir.display()
                );
                None
            }
        };
        let since_prev = last_end.map(|t| t.elapsed());
        let result = run_one_game(
            &endpoint,
            &cfg.bot,
            &cards,
            &Subscribe {
                participant_id: &cfg.participant_id,
                auth_token: &cfg.auth_token,
                bucket: &cfg.bucket,
                room: &cfg.room,
                vs_bot: &cfg.vs,
                decklist: decklist.as_ref(),
                display_name: &cfg.name,
                agent: cfg.agent.as_ref(),
            },
            &GameParams {
                seed: game_seed,
                game_no: game + 1,
                since_prev,
                verbose: cfg.verbose,
            },
            logger.as_mut(),
        );
        match result {
            Ok(report) => {
                tally.record(report.outcome);
                if let Some(l) = logger.as_mut() {
                    l.human(&format!("\n=== RESULT: {} ===", report.summary));
                }
                eprintln!(
                    "[connect] #{} 結果: {} vs {} — 対局 {}s ｜ 通算 {tally}（{}）",
                    game + 1,
                    outcome_label(report.outcome),
                    report.opponent,
                    report.game.as_secs(),
                    report.summary,
                );
                last_end = Some(Instant::now());
            }
            Err(e) => {
                // 単発実行ならそのまま失敗で終わる。--forever のときは 1 局のエラー
                // (切断・再接続失敗・一時的なマッチ失敗等) で全体を落とさず、バックオフして潜り直す。
                if !cfg.forever {
                    return Err(e);
                }
                eprintln!(
                    "[connect] #{} エラー: {e} — {}s 後に再試行",
                    game + 1,
                    RETRY_BACKOFF.as_secs()
                );
                std::thread::sleep(RETRY_BACKOFF);
            }
        }
        game += 1;
    }
    Ok(())
}

/// 引数を `Config` にパースする。`--help` を見たら `Ok(None)` (呼び元は正常終了)。
fn parse_args(argv: &[String]) -> Result<Option<Config>, String> {
    let mut server: Option<String> = None;
    let mut bot = "random".to_string();
    let mut seed: u64 = 42;
    let mut games: u32 = 1;
    let mut forever = false;
    let mut verbose = false;
    let mut deck_path: Option<String> = None;
    let mut cards_dir = DEFAULT_CARDS_DIR.to_string();
    let mut log_dir = DEFAULT_LOG_DIR.to_string();
    let mut participant_id = String::new();
    let mut auth_token = String::new();
    let mut bucket = String::new();
    let mut room = String::new();
    let mut vs = String::new();
    let mut name = String::new();
    let mut agent_name: Option<String> = None;
    let mut agent_version: Option<String> = None;

    let mut iter = argv.iter();
    while let Some(arg) = iter.next() {
        let mut next = |name: &str| {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match arg.as_str() {
            "--server" => server = Some(next("--server")?),
            "--bot" => bot = next("--bot")?,
            "--seed" => {
                seed = next("--seed")?
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?;
            }
            "--games" => {
                games = next("--games")?
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?;
            }
            "--forever" => forever = true,
            "--verbose" | "-v" => verbose = true,
            "--deck" => deck_path = Some(next("--deck")?),
            "--cards-dir" => cards_dir = next("--cards-dir")?,
            "--log-dir" => log_dir = next("--log-dir")?,
            "--room" => room = next("--room")?,
            "--vs" => vs = next("--vs")?,
            "--participant-id" => participant_id = next("--participant-id")?,
            "--auth-token" => auth_token = next("--auth-token")?,
            "--bucket" => bucket = next("--bucket")?,
            "--name" => name = next("--name")?,
            "--agent-name" => agent_name = Some(next("--agent-name")?),
            "--agent-version" => agent_version = Some(next("--agent-version")?),
            "-h" | "--help" => {
                eprintln!("{HELP}");
                return Ok(None);
            }
            other => return Err(format!("unknown arg: {other}")),
        }
    }

    let server = server.ok_or("connect requires --server wss://HOST (or ws://HOST:PORT)")?;
    let agent = agent_info_from_args(agent_name, agent_version)?;
    // 表示名を省略したら bot 名を使う (上流の connect と同じ)。
    if name.is_empty() {
        name.clone_from(&bot);
    }
    Ok(Some(Config {
        server,
        bot,
        seed,
        games,
        forever,
        verbose,
        deck_path,
        cards_dir,
        log_dir,
        participant_id,
        auth_token,
        bucket,
        room,
        vs,
        name,
        agent,
    }))
}

/// `--agent-name` と `--agent-version` から `subscribe.agent` を作る。両方揃えば Some、
/// どちらも無ければ None、片方だけはエラー (申告の取り違えを防ぐ。上流の connect と同じ)。
fn agent_info_from_args(
    name: Option<String>,
    version: Option<String>,
) -> Result<Option<AgentInfo>, String> {
    match (name, version) {
        (Some(name), Some(version)) => Ok(Some(AgentInfo { name, version })),
        (None, None) => Ok(None),
        _ => Err("--agent-name and --agent-version must be given together".to_string()),
    }
}

/// GameEnd のサマリ表記。`winner=None` は引き分け (両者同時に終局条件達成) なので "Draw"。
fn game_end_summary(winner: Option<WirePlayerId>, reason: &str) -> String {
    let w = winner.map_or_else(|| "Draw".to_string(), |p| format!("{p:?}"));
    format!("winner={w} reason={reason}")
}

/// ログ表示用の intent ラベル (`vs-bot:NAME` / `room:ID` / `ladder`)。
/// 無指定は run() のガードで弾かれるのでここには来ない (防御的に "none")。
fn intent_label(cfg: &Config) -> String {
    if !cfg.vs.is_empty() {
        format!("vs-bot:{}", cfg.vs)
    } else if !cfg.room.is_empty() {
        format!("room:{}", cfg.room)
    } else if !cfg.participant_id.is_empty() {
        "ladder".to_string()
    } else {
        "none".to_string()
    }
}

/// 棋譜ディレクトリ名に使う相手ラベル (ファイル名安全に sanitize 済み)。
fn opp_label(cfg: &Config) -> String {
    if !cfg.vs.is_empty() {
        sanitize(&cfg.vs)
    } else if !cfg.room.is_empty() {
        format!("room-{}", sanitize(&cfg.room))
    } else if !cfg.participant_id.is_empty() {
        "ladder".to_string()
    } else {
        "none".to_string()
    }
}

/// ファイル名に使えない文字を `_` に潰す (bot 名 / room ID はほぼ英数だが念のため)。
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// 現在時刻 (UTC) を `YYYY-MM-DDThhmmss` で返す。棋譜ディレクトリ名専用。
fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    fmt_utc(secs)
}

/// Unix 秒 (UTC) を `YYYY-MM-DDThhmmss` に整形する純粋関数。
/// 日付変換は Howard Hinnant の civil-from-days (依存なしで実装)。
fn fmt_utc(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let sod = secs % 86_400;
    let (hh, mm, ss) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}{mm:02}{ss:02}")
}

/// subscribe に載せる intent / 認証 / 持参デッキ一式。
struct Subscribe<'a> {
    participant_id: &'a str,
    auth_token: &'a str,
    bucket: &'a str,
    room: &'a str,
    vs_bot: &'a str,
    decklist: Option<&'a DeckList>,
    display_name: &'a str,
    agent: Option<&'a AgentInfo>,
}

/// 1 局の結果区分 (要約表示・通算集計用)。
#[derive(Clone, Copy)]
enum Outcome {
    Win,
    Loss,
    Draw,
}

/// 結果区分の日本語ラベル。
fn outcome_label(o: Outcome) -> &'static str {
    match o {
        Outcome::Win => "勝ち",
        Outcome::Loss => "負け",
        Outcome::Draw => "引分",
    }
}

/// `subscribed.your_player` (WirePlayer) と `game_end.winner` (WirePlayerId) は別型なので橋渡しする。
fn same_player(a: WirePlayer, b: WirePlayerId) -> bool {
    matches!(
        (a, b),
        (WirePlayer::P1, WirePlayerId::P1) | (WirePlayer::P2, WirePlayerId::P2)
    )
}

/// 自分の手番と勝者から勝敗を判定する。winner=None は引き分け。
fn classify(your: Option<WirePlayer>, winner: Option<WirePlayerId>) -> Outcome {
    match (your, winner) {
        (_, None) => Outcome::Draw,
        (Some(y), Some(w)) if same_player(y, w) => Outcome::Win,
        (_, Some(_)) => Outcome::Loss,
    }
}

/// 通算成績 (W/L/D)。`--forever` で局をまたいで積み上げる。
#[derive(Default, Clone, Copy)]
struct Tally {
    wins: u32,
    losses: u32,
    draws: u32,
}

impl Tally {
    fn record(&mut self, o: Outcome) {
        match o {
            Outcome::Win => self.wins += 1,
            Outcome::Loss => self.losses += 1,
            Outcome::Draw => self.draws += 1,
        }
    }
}

impl std::fmt::Display for Tally {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}勝{}敗{}分", self.wins, self.losses, self.draws)
    }
}

/// `run_one_game` に渡す 1 局分のパラメータ (引数を束ねる)。
#[derive(Clone, Copy)]
struct GameParams {
    seed: u64,
    /// 通算局番号 (1 始まり、表示用)。
    game_no: u64,
    /// 前局終了からの経過 (待機表示用)。初局は None。
    since_prev: Option<Duration>,
    /// 受信 event を逐次ダンプするか (`--verbose`)。
    verbose: bool,
}

/// `run_one_game` が 1 局終えて返す要約 (呼び元が通算集計・結果表示に使う)。
struct GameReport {
    summary: String,
    outcome: Outcome,
    opponent: String,
    /// マッチ成立から終局までの実時間 (表示専用)。
    game: Duration,
}

/// マッチング待機中、`待機中… Ns` を一定間隔で stderr に出す軽量ワーカ。
/// 別スレッドで経過秒を表示するだけで、bot 判断や `rng` には一切触れない
/// (棋譜命名の `SystemTime` と同様、シード固定の再現性に影響しない)。
struct Ticker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Ticker {
    /// 待機表示を開始する。`game_no` は通算局番号、`since_prev` は前局終了からの経過。
    fn start(game_no: u64, since_prev: Option<Duration>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            let mut next_at = TICKER_INTERVAL_SECS;
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                let secs = started.elapsed().as_secs();
                if secs >= next_at {
                    next_at += TICKER_INTERVAL_SECS;
                    let prev = since_prev.map_or_else(String::new, |d| {
                        format!("（前局終了から {}s）", d.as_secs() + secs)
                    });
                    eprintln!("[connect] #{game_no} 待機中… マッチング待ち {secs}s{prev}");
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    /// 表示を止めてスレッドを回収する (マッチ成立 / 局終了 / エラー時)。冪等。
    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 1 接続をまたいで保持する状態。再接続 (`session_token` + `from_seq` で同一マッチを再開) と
/// エラー再応答 (直近の request/prompt に対し合法手で応答し直す) に必要な最小限を覚えておく。
#[derive(Default)]
struct LoopState {
    /// `subscribed` で受け取ったマッチ ID / 再接続トークン。再接続 subscribe に載せる。
    match_id: String,
    session_token: String,
    /// 受信済み event の最大 seq。再接続の `from_seq` と `pong.last_seen_seq` に使う。
    last_seq: u64,
    /// 直前に `illegal_choice` を受けた prompt の request_id。サーバは同じ prompt を
    /// `resent: true` で送り直すので、その prompt には bot ではなく `RandomPolicy` で答える。
    illegal_choice_for: Option<String>,
    /// `--verbose` 指定時のみ受信 event を [event] 行でダンプする。
    verbose: bool,
    /// `subscribed` で確定する自分の手番 / 対戦相手 ID (要約表示・勝敗判定用)。
    your_player: Option<WirePlayer>,
    opponent: String,
    /// `game_end` で確定する (勝者, 理由)。winner=None は引き分け。
    ended: Option<(Option<WirePlayerId>, String)>,
}

/// 1 局分: WS 接続 → subscribe → Request/Prompt を bot で応答 → GameEnd で終了。
/// 途中で切れたら `session_token` + `from_seq` で同じ対局へ再接続を試みる。
fn run_one_game(
    endpoint: &Endpoint,
    bot_name: &str,
    cards: &CardFacts,
    sub: &Subscribe<'_>,
    params: &GameParams,
    mut log: Option<&mut MatchLogger>,
) -> Result<GameReport, String> {
    let GameParams {
        seed,
        game_no,
        since_prev,
        verbose,
    } = *params;
    eprintln!(
        "[connect] #{game_no} 対戦相手を探索中…{}",
        since_prev.map_or_else(String::new, |d| format!(
            "（前局終了から {}s）",
            d.as_secs()
        ))
    );
    let mut tx = WsClient::connect(&endpoint.host, endpoint.port, endpoint.secure)
        .map_err(|e| format!("connect {}:{}: {e}", endpoint.host, endpoint.port))?;
    let mut policy = bots::build(bot_name, cards).ok_or("unknown bot")?;
    let mut seed_bytes = [0u8; 32];
    seed_bytes[..8].copy_from_slice(&seed.to_le_bytes());
    let mut rng = ChaCha20Rng::from_seed(seed_bytes);
    let mut state = LoopState {
        verbose,
        ..Default::default()
    };

    // 初回 subscribe (intent 付き)。再接続時は reconnect() が別の subscribe を送る。
    let subscribe = ClientMessage::Subscribe(SubscribeMsg {
        match_id: String::new(),
        session_token: String::new(),
        from_seq: 0,
        participant_id: sub.participant_id.to_string(),
        auth_token: sub.auth_token.to_string(),
        bucket: sub.bucket.to_string(),
        room: sub.room.to_string(),
        vs_bot: sub.vs_bot.to_string(),
        decklist: sub.decklist.cloned(),
        display_name: sub.display_name.to_string(),
        agent: sub.agent.cloned().map(Box::new),
    });
    if let Some(l) = &mut log {
        l.raw("send", &subscribe);
    }
    tx.send(&subscribe)
        .map_err(|e| format!("send subscribe: {e}"))?;

    // マッチ待機の経過表示。最初のメッセージ (subscribed) が来たら止める (Drop でも確実に停止)。
    let wait_start = Instant::now();
    let mut ticker = Ticker::start(game_no, since_prev);
    let mut match_start: Option<Instant> = None;

    loop {
        let msg = match tx.recv() {
            Ok(m) => m,
            Err(TransportError::Closed) => {
                // subscribed 前 (session_token 未取得) に切れたら再開しようがないので諦める。
                if state.session_token.is_empty() {
                    eprintln!("[connect] disconnected before subscribe completed; giving up");
                    break;
                }
                if let Some(new_tx) = reconnect(endpoint, &state, log.as_deref_mut()) {
                    tx = new_tx;
                    continue;
                }
                eprintln!(
                    "[connect] reconnect failed after {RECONNECT_MAX_ATTEMPTS} attempts; giving up"
                );
                break;
            }
            Err(e) => return Err(format!("recv: {e}")),
        };
        if let Some(l) = &mut log {
            l.raw("recv", &msg);
        }
        let ended = handle_server_msg(
            msg,
            &mut policy,
            &mut rng,
            &mut tx,
            &mut state,
            log.as_deref_mut(),
        )?;
        // subscribed で自分の手番が確定した瞬間 = マッチ成立。待機表示を止めて一報する。
        if match_start.is_none() {
            if let Some(yp) = state.your_player {
                ticker.stop();
                match_start = Some(Instant::now());
                eprintln!(
                    "[connect] #{game_no} マッチ成立 vs {} （自分={yp:?}）— 待機 {}s",
                    state.opponent,
                    wait_start.elapsed().as_secs()
                );
            }
        }
        if ended.is_some() {
            break;
        }
    }
    ticker.stop();

    // game_end まで到達せず切れたら結果なし。--forever 側はこれをエラー扱いで再潜行する。
    let game = match_start.map_or(Duration::ZERO, |m| m.elapsed());
    let Some((winner, reason)) = state.ended.take() else {
        return Err("disconnected before game end".to_string());
    };
    Ok(GameReport {
        summary: game_end_summary(winner, &reason),
        outcome: classify(state.your_player, winner),
        opponent: state.opponent.clone(),
        game,
    })
}

/// 切断後の再接続。`session_token` + `match_id` + `from_seq=last_seq` で同じ対局の再開を依頼する。
/// 成功すると再接続済みの [`WsClient`] を返す。`RECONNECT_MAX_ATTEMPTS` 回失敗したら `None`。
/// 待ち時間は接続管理専用で、bot 判断や `rng` には渡さない (再現性に影響しない)。
fn reconnect(
    endpoint: &Endpoint,
    state: &LoopState,
    mut log: Option<&mut MatchLogger>,
) -> Option<WsClient> {
    for attempt in 1..=RECONNECT_MAX_ATTEMPTS {
        std::thread::sleep(std::time::Duration::from_millis(
            RECONNECT_BACKOFF_MS * u64::from(attempt),
        ));
        eprintln!("[connect] reconnect attempt {attempt}/{RECONNECT_MAX_ATTEMPTS} …");
        let Ok(mut tx) = WsClient::connect(&endpoint.host, endpoint.port, endpoint.secure) else {
            continue;
        };
        let resub = ClientMessage::Subscribe(SubscribeMsg {
            match_id: state.match_id.clone(),
            session_token: state.session_token.clone(),
            from_seq: state.last_seq,
            ..Default::default()
        });
        if let Some(l) = &mut log {
            l.raw("send", &resub);
        }
        if tx.send(&resub).is_ok() {
            eprintln!(
                "[connect] reconnected (resume match {} from_seq {})",
                state.match_id, state.last_seq
            );
            if let Some(l) = &mut log {
                l.human(&format!(
                    "[reconnect] resumed match {} from_seq {}",
                    state.match_id, state.last_seq
                ));
            }
            return Some(tx);
        }
    }
    None
}

/// 受信 1 メッセージを処理する。`request`/`prompt`/`ping` には応答を送り返す。
/// `GameEnd` を受けたら `Some(summary)` を返し、呼び元のループを終わらせる。
/// 再接続・エラー再応答に要る情報 (session_token / last_seq / 直近 request-prompt) は
/// `state` に記録する。
fn handle_server_msg(
    msg: ServerMessage,
    policy: &mut Box<dyn bots::BotPolicy>,
    rng: &mut ChaCha20Rng,
    tx: &mut WsClient,
    state: &mut LoopState,
    mut log: Option<&mut MatchLogger>,
) -> Result<Option<String>, String> {
    match msg {
        ServerMessage::Subscribed(s) => {
            // 再接続に要る match_id / session_token を控える (再接続時は最新値で上書き)。
            state.match_id.clone_from(&s.match_id);
            state.session_token.clone_from(&s.session_token);
            // メジャー版が違うサーバとは互換が壊れている (知らない形のメッセージで止まりうる)。切らずに知らせる。
            if !ptcg_dragapult_bots::wire::protocol::same_major_version(&s.protocol_version) {
                let client_version = ptcg_dragapult_bots::wire::protocol::PROTOCOL_VERSION;
                eprintln!(
                    "[connect] warning: server protocol_version {} differs from this client ({client_version}) \
                     in the major version. Update the client (https://github.com/1ulce/PTCG_AI_Battle_Client).",
                    s.protocol_version
                );
            }
            // 要約表示・勝敗判定に要る自分の手番 / 対戦相手を控える。
            state.your_player = Some(s.your_player);
            state.opponent.clone_from(&s.opponent.ai_id);
            if let Some(l) = &mut log {
                l.human(&format!(
                    "=== MATCH {} — you are {:?} vs {} ===",
                    s.match_id, s.your_player, s.opponent.ai_id
                ));
            }
        }
        ServerMessage::Error(err) => {
            eprintln!("[connect] server error: {err:?}");
            if let Some(l) = &mut log {
                l.human(&format!("[error] {err:?}"));
            }
            // 持参デッキの検証拒否は、機械可読な理由 (deck_errors) を 1 行ずつ表示する。
            if let Some(lines) = format_deck_errors(&err) {
                for line in &lines {
                    eprintln!("[connect] deck rejected: {line}");
                }
            }
            note_recoverable_error(&err, state, log.as_deref_mut());
        }
        ServerMessage::Event(ev) => {
            // 受信済みの最大 seq を控える (再接続の from_seq / pong に使う)。
            state.last_seq = state.last_seq.max(ev.seq);
            // 流れログ: --verbose のときだけ全 event を stderr にダンプ (棋譜には常に残す)。
            if state.verbose {
                eprintln!("[event] seq={} actor={:?} {:?}", ev.seq, ev.actor, ev.event);
            }
            if let Some(l) = &mut log {
                l.human(&format!(
                    "[event] seq={} actor={:?} {:?}",
                    ev.seq, ev.actor, ev.event
                ));
            }
            if let EventDto::GameEnd { winner, reason } = &ev.event {
                state.ended = Some((*winner, reason.clone()));
                return Ok(Some(game_end_summary(*winner, reason)));
            }
        }
        ServerMessage::Request(req) => {
            if let Some(l) = &mut log {
                l.human(&format_request(&req));
            }
            let action = policy
                .choose_action(&req, rng)
                .map_err(|e| format!("choose_action: {e}"))?;
            if let Some(l) = &mut log {
                l.human(&format!("  >> chose: {}", compact(&action)));
            }
            let resp = ClientMessage::Response(ResponseMsg {
                request_id: req.request_id.clone(),
                action,
            });
            // 新しい request が来たら、前の prompt の illegal_choice の記録は要らない。
            state.illegal_choice_for = None;
            if let Some(l) = &mut log {
                l.raw("send", &resp);
            }
            tx.send(&resp).map_err(|e| format!("send response: {e}"))?;
        }
        ServerMessage::Prompt(p) => answer_prompt(&p, policy, rng, tx, state, log)?,
        ServerMessage::Ping(_) => {
            let pong = ClientMessage::Pong(PongMsg {
                last_seen_seq: state.last_seq,
            });
            if let Some(l) = &mut log {
                l.raw("send", &pong);
            }
            tx.send(&pong).map_err(|e| format!("send pong: {e}"))?;
        }
    }
    Ok(None)
}

/// `prompt` に応答する (illegal_choice のあと送り直された prompt は `RandomPolicy` で答える)。
fn answer_prompt(
    p: &PromptMsg,
    policy: &mut Box<dyn bots::BotPolicy>,
    rng: &mut ChaCha20Rng,
    tx: &mut WsClient,
    state: &mut LoopState,
    mut log: Option<&mut MatchLogger>,
) -> Result<(), String> {
    if let Some(l) = &mut log {
        l.human(&format_prompt(p));
    }
    // illegal_choice のあと送り直された prompt には RandomPolicy で答える
    // (bot に聞き直すと同じ不正な選択を繰り返しうる)。
    let fallback = answer_with_random(state, p);
    if !fallback {
        state.illegal_choice_for = None;
    }
    let choice = if fallback {
        bots::RandomPolicy.choose_prompt(p, rng)
    } else {
        policy.choose_prompt(p, rng)
    };
    if let Some(l) = &mut log {
        l.human(&format!(
            "  >> {}: selected={:?} counts={:?} yes={:?} branch={:?}",
            if fallback {
                "recover(illegal_choice)"
            } else {
                "choice"
            },
            choice.selected,
            choice.counts,
            choice.yes,
            choice.branch_index
        ));
    }
    let chc = ClientMessage::Choice(ChoiceMsg {
        request_id: p.request_id.clone(),
        selected: choice.selected,
        counts: choice.counts,
        yes: choice.yes,
        branch_index: choice.branch_index,
    });
    if let Some(l) = &mut log {
        l.raw("send", &chc);
    }
    tx.send(&chc).map_err(|e| format!("send choice: {e}"))?;
    Ok(())
}

/// 非 fatal なエラーの扱い (サーバ実装に合わせる)。
///
/// - `illegal_choice`: サーバは同じ prompt を `resent: true` で送り直して待つ。いまここで応答は送らず、
///   送り直された prompt に [`answer_with_random`] で `RandomPolicy` を使うよう記録する
///   (不正な選択が続くとサーバは引き分け (`InternalError`) で終局させる)。
/// - `illegal_action`: サーバはその場で `end_turn` に差し替えて進む。再応答は送らない
///   (同じ request_id にもう一度送ると、次の問いへの応答と取り違えられる)。
fn note_recoverable_error(err: &ErrorMsg, state: &mut LoopState, log: Option<&mut MatchLogger>) {
    if err.fatal {
        return;
    }
    match err.code {
        ErrorCode::IllegalChoice => {
            state.illegal_choice_for.clone_from(&err.related_request_id);
        }
        ErrorCode::IllegalAction => {
            if let Some(l) = log {
                l.human("  >> server substituted end_turn for the illegal action");
            }
        }
        _ => {}
    }
}

/// この prompt に bot ではなく `RandomPolicy` で答えるか (直前に同じ request_id で
/// `illegal_choice` を受け、サーバが送り直してきた prompt か)。
fn answer_with_random(state: &LoopState, p: &PromptMsg) -> bool {
    state.illegal_choice_for.as_deref() == Some(p.request_id.as_str())
}

/// `invalid_deck` エラーの `deck_errors` を人間向けの行にする (それ以外のエラーは `None`)。
fn format_deck_errors(err: &ErrorMsg) -> Option<Vec<String>> {
    if err.code != ErrorCode::InvalidDeck {
        return None;
    }
    let errors = err.deck_errors.as_deref().unwrap_or_default();
    Some(
        errors
            .iter()
            .map(|e| match e {
                DeckErrorDto::UnknownCard { slug } => format!("unknown card: {slug}"),
                DeckErrorDto::ZeroCount { slug } => format!("count is 0: {slug}"),
                DeckErrorDto::WrongSize { actual, expected } => {
                    format!("deck has {actual} cards (must be {expected})")
                }
                DeckErrorDto::DuplicateExceeded {
                    slug,
                    count,
                    name,
                    slugs,
                } => {
                    let label = if name.is_empty() { slug } else { name };
                    let cards = if slugs.is_empty() {
                        slug.clone()
                    } else {
                        slugs.join(", ")
                    };
                    format!("too many copies of {label}: {count} ({cards})")
                }
                DeckErrorDto::AceSpecConflict { count } => {
                    format!("more than one ACE SPEC: {count}")
                }
                DeckErrorDto::RadiantDistinctExceeded { distinct, count } => match count {
                    Some(n) => {
                        format!("more than one Radiant Pokemon: {n} cards ({distinct} kinds)")
                    }
                    None => format!("more than one Radiant Pokemon: {distinct} kinds"),
                },
                DeckErrorDto::UnsupportedRegulation { slug, mark } => {
                    format!("regulation mark {mark} is not allowed: {slug}")
                }
            })
            .collect(),
    )
}

/// マッチ棋譜を 2 ファイルに残す: `raw.jsonl` (送受信 JSON 全文) と `match.log` (人間可読)。
struct MatchLogger {
    raw: std::fs::File,
    human: std::fs::File,
}

impl MatchLogger {
    fn create(dir: &std::path::Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let raw = std::fs::File::create(dir.join("raw.jsonl"))?;
        let human = std::fs::File::create(dir.join("match.log"))?;
        Ok(Self { raw, human })
    }

    /// 送受信したメッセージを完全な JSON で 1 行記録する (`{"t":"recv"|"send","msg":{...}}`)。
    fn raw<T: serde::Serialize>(&mut self, dir: &str, msg: &T) {
        let line = serde_json::json!({ "t": dir, "msg": msg });
        let _ = writeln!(self.raw, "{line}");
    }

    /// 人間可読ログに 1 行追記する。
    fn human(&mut self, s: &str) {
        let _ = writeln!(self.human, "{s}");
    }
}

/// `request` を人間可読に整形 (盤面要約 + 選択肢一覧)。
fn format_request(req: &RequestMsg) -> String {
    let mut out = format!(
        "\n== request {} (turn {}, phase {}, active {}){} ==\n{}",
        req.request_id,
        req.state.turn,
        req.state.phase,
        req.state.active_player,
        if req.resent { " [resent]" } else { "" },
        format_state(&req.state),
    );
    out.push_str("\n  legal actions:");
    for (i, a) in req.legal_actions.iter().enumerate() {
        let _ = write!(out, "\n    [{i}] {}", compact(a));
    }
    out
}

/// `prompt` を人間可読に整形 (種別 + 選ぶ個数 + 中身)。
fn format_prompt(p: &PromptMsg) -> String {
    format!(
        "\n-- prompt {} (parent {}, choose {}..{}){} --\n  kind: {}",
        p.request_id,
        p.parent_request_id,
        p.min,
        p.max,
        if p.resent { " [resent]" } else { "" },
        compact(&p.kind),
    )
}

/// 盤面 state を数行に要約 (両者の場・手札枚数・サイド・スタジアム)。
fn format_state(s: &StateDto) -> String {
    let mut out = String::new();
    if let Some(st) = &s.stadium {
        let _ = writeln!(out, "  stadium: {}", st.card.as_deref().unwrap_or("?"));
    }
    out.push_str(&format_player("me ", &s.me));
    out.push('\n');
    out.push_str(&format_player("opp", &s.opp));
    out
}

fn format_player(label: &str, pv: &PlayerView) -> String {
    let active = pv
        .active
        .as_ref()
        .map_or_else(|| "(none)".to_string(), format_pokemon);
    let bench = if pv.bench.is_empty() {
        "(empty)".to_string()
    } else {
        pv.bench
            .iter()
            .map(format_pokemon)
            .collect::<Vec<_>>()
            .join(" | ")
    };
    format!(
        "  {label} active: {active}\n  {label} bench : {bench}\n  {label} hand={} deck={} prizes={} discard={} lost={}",
        pv.hand.len(),
        pv.deck_size,
        pv.prizes.len(),
        pv.discard.len(),
        pv.lost_zone.len(),
    )
}

fn format_pokemon(p: &PokemonInPlayDto) -> String {
    let name = p.card.as_deref().unwrap_or("?");
    let hp = p.hp_max.saturating_sub(p.damage);
    let mut s = format!("{name}#{} HP{hp}/{}", p.entity_id, p.hp_max);
    if !p.energy_attached.is_empty() {
        let _ = write!(s, " E×{}", p.energy_attached.len());
    }
    if let Some(t) = &p.tool_attached {
        let _ = write!(s, " tool:{}", t.card.as_deref().unwrap_or("?"));
    }
    if let Some(t) = &p.tool_attached_extra {
        let _ = write!(s, " tool:{}", t.card.as_deref().unwrap_or("?"));
    }
    if !p.status_conditions.is_empty() {
        let _ = write!(s, " [{}]", p.status_conditions.join(","));
    }
    s
}

/// 任意の Serialize 値をコンパクト JSON 文字列にする (選択肢の表示用)。
fn compact<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "<unserializable>".to_string())
}

/// `ws://host:port` / `wss://host` を `(host, port, secure)` に分解する。
/// scheme が `wss://` なら `secure=true`。ポート省略時は既定 (wss=443 / ws=80) を補う。
fn parse_ws_server(s: &str) -> Result<(String, u16, bool), String> {
    let (rest, secure) = if let Some(r) = s.strip_prefix("wss://") {
        (r, true)
    } else if let Some(r) = s.strip_prefix("ws://") {
        (r, false)
    } else {
        (s, false)
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, port_str)) => {
            let p: u16 = port_str
                .parse()
                .map_err(|e: std::num::ParseIntError| format!("bad port in --server {s:?}: {e}"))?;
            (h, p)
        }
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(format!("--server has empty host (got {s:?})"));
    }
    Ok((host.to_string(), port, secure))
}

const HELP: &str = "\
connect — Dragapult ex bot を WebSocket クライアントにしてリモート serve へ接続する

USAGE:
    connect --server wss://HOST [OPTIONS]

OPTIONS:
    --server URL              接続先 (必須)。wss://HOST (TLS, 既定 443) / ws://HOST:PORT (平文)
    --bot NAME                random | dragapult-takeuchi | dragapult-yopifutto (既定 random)
    --deck PATH               持参デッキ YAML (BYO)
    --games N                 繰り返し試合数 (既定 1)
    --forever                 1 局終わるたびに再接続して潜り続ける (ladder 用、--games を無視)。
                              Ctrl-C まで継続。1 局のエラーは数秒バックオフして再試行
    --verbose, -v             受信した全 event を [event] 行で逐次表示する (既定は要約のみ)。
                              要約なしでも棋譜 (match.log / raw.jsonl) には全 event が残る
    --seed S                  乱数シード (既定 42)
    --cards-dir DIR           pokemon-card-data の cards ディレクトリ (既定 data/pokemon-card-data/cards)
    --log-dir DIR             棋譜の保存先 (既定 target/matches)。各局を 1 ディレクトリに保存
    --room ID                 プライベートルーム intent
    --vs NAME                 サーバ内蔵 bot を相手に指定
    --participant-id ID --auth-token TOK [--bucket B]   ladder intent
    --name NAME               web の「進行中の対戦」等に出す表示名 (既定は --bot の名前。ladder では使われない)
    --agent-name NAME --agent-version VER
                              打ち手 (モデル) の名前と版の自己申告 (subscribe.agent)。両方そろえて指定。
                              ladder の試合の記録の席に入る (サーバは検証しない)";

#[cfg(test)]
mod tests {
    use super::{
        answer_with_random, fmt_utc, format_deck_errors, format_pokemon, game_end_summary,
        intent_label, note_recoverable_error, opp_label, parse_args, parse_ws_server, sanitize,
        Config, LoopState,
    };
    use ptcg_dragapult_bots::wire::event::WirePlayerId;
    use ptcg_dragapult_bots::wire::protocol::{
        ClockSnapshot, PromptDto, PromptMsg, WireClockOwner,
    };
    use ptcg_dragapult_bots::wire::protocol::{DeckErrorDto, ErrorCode, ErrorMsg};
    use ptcg_dragapult_bots::wire::state::PokemonInPlayDto;

    /// illegal_choice を受けた request_id の prompt (送り直し) だけ RandomPolicy で答える。
    /// illegal_action では何も記録しない (サーバが end_turn に差し替えて進む)。
    #[test]
    fn illegal_choice_marks_the_resent_prompt_for_random_answer() {
        let prompt = |id: &str| PromptMsg {
            request_id: id.to_string(),
            parent_request_id: String::new(),
            resent: true,
            kind: PromptDto::ChooseTargetPokemon {
                targets: vec![1, 2],
            },
            min: 2,
            max: 2,
            state: None,
            shuffle_after: false,
            clock: ClockSnapshot {
                my_remaining_ms: 0,
                opp_remaining_ms: 0,
                running_for: WireClockOwner::Me,
                my_deadline_unix_ms: None,
            },
        };
        let err = |code, rid: &str| ErrorMsg {
            code,
            message: String::new(),
            related_request_id: Some(rid.to_string()),
            fatal: false,
            deck_errors: None,
        };
        let mut state = LoopState::default();
        note_recoverable_error(&err(ErrorCode::IllegalAction, "r-0001"), &mut state, None);
        assert!(state.illegal_choice_for.is_none());
        note_recoverable_error(&err(ErrorCode::IllegalChoice, "p-0002"), &mut state, None);
        assert!(answer_with_random(&state, &prompt("p-0002")));
        assert!(!answer_with_random(&state, &prompt("p-0003")));
        // fatal なエラーは記録しない。
        let mut state = LoopState::default();
        let mut fatal = err(ErrorCode::IllegalChoice, "p-0002");
        fatal.fatal = true;
        note_recoverable_error(&fatal, &mut state, None);
        assert!(!answer_with_random(&state, &prompt("p-0002")));
    }

    #[test]
    fn game_end_summary_renders_draw_for_none() {
        // 勝者ありは P1/P2、winner=None は引き分けなので "Draw"。
        assert_eq!(
            game_end_summary(Some(WirePlayerId::P1), "PrizeTaken"),
            "winner=P1 reason=PrizeTaken"
        );
        assert_eq!(
            game_end_summary(Some(WirePlayerId::P2), "DeckOut"),
            "winner=P2 reason=DeckOut"
        );
        assert_eq!(
            game_end_summary(None, "PrizeTaken"),
            "winner=Draw reason=PrizeTaken"
        );
    }

    /// テスト用の最小 Config (intent 系フィールドだけ後で上書きする)。
    fn base_cfg() -> Config {
        Config {
            server: "wss://h".to_string(),
            bot: "dragapult-takeuchi".to_string(),
            seed: 42,
            games: 1,
            forever: false,
            verbose: false,
            deck_path: None,
            cards_dir: String::new(),
            log_dir: String::new(),
            participant_id: String::new(),
            auth_token: String::new(),
            bucket: String::new(),
            room: String::new(),
            vs: String::new(),
            name: String::new(),
            agent: None,
        }
    }

    #[test]
    fn fmt_utc_known_timestamps() {
        assert_eq!(fmt_utc(0), "1970-01-01T000000");
        // 1_700_000_000 = 2023-11-14 22:13:20 UTC (広く知られた値)。
        assert_eq!(fmt_utc(1_700_000_000), "2023-11-14T221320");
        // 閏日 2024-02-29 00:00:00 UTC。
        assert_eq!(fmt_utc(1_709_164_800), "2024-02-29T000000");
    }

    #[test]
    fn sanitize_keeps_safe_chars_replaces_rest() {
        assert_eq!(sanitize("dragapult-takeuchi"), "dragapult-takeuchi");
        assert_eq!(sanitize("room_1"), "room_1");
        assert_eq!(sanitize("a/b c:d"), "a_b_c_d");
    }

    #[test]
    fn intent_and_opp_labels_follow_priority() {
        // vs-bot が最優先。
        let mut c = base_cfg();
        c.vs = "yopifutto".to_string();
        c.room = "r1".to_string(); // 同時指定でも vs が勝つ
        assert_eq!(intent_label(&c), "vs-bot:yopifutto");
        assert_eq!(opp_label(&c), "yopifutto");

        // room は opp_label で room- 接頭辞 + sanitize。
        let mut c = base_cfg();
        c.room = "my room".to_string();
        assert_eq!(intent_label(&c), "room:my room");
        assert_eq!(opp_label(&c), "room-my_room");

        // 何も無ければ "none" (open は廃止、run() のガードで弾かれる)。
        let c = base_cfg();
        assert_eq!(intent_label(&c), "none");
        assert_eq!(opp_label(&c), "none");

        // participant_id だけなら ladder。
        let mut c = base_cfg();
        c.participant_id = "p1".to_string();
        assert_eq!(intent_label(&c), "ladder");
        assert_eq!(opp_label(&c), "ladder");
    }

    #[test]
    fn format_pokemon_summarizes_hp_energy_status() {
        let p = PokemonInPlayDto {
            entity_id: 12,
            card: Some("dragapult-ex".to_string()),
            stage: "stage_2".to_string(),
            evolution_stack: vec![10, 11],
            hp_max: 320,
            damage: 60,
            energy_attached: vec![],
            tool_attached: None,
            tool_attached_extra: None,
            status_conditions: vec!["burned".to_string()],
            abilities_used_this_turn: vec![],
            is_terastallized: false,
            turn_in_play: 4,
        };
        // HP は max-damage、状態異常は [..] で付く。エネ 0 なら E× は出ない。
        assert_eq!(format_pokemon(&p), "dragapult-ex#12 HP260/320 [burned]");
    }

    /// `--name` を省略すると表示名は bot 名、指定すればその名前 (subscribe.display_name に載る)。
    #[test]
    fn display_name_defaults_to_bot_name() {
        let args = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        let cfg = parse_args(&args(&[
            "--server", "wss://h", "--bot", "random", "--room", "r",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(cfg.name, "random");
        let cfg = parse_args(&args(&[
            "--server", "wss://h", "--name", "my-bot", "--room", "r",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(cfg.name, "my-bot");
    }

    /// `--agent-name` と `--agent-version` は両方そろえたときだけ subscribe.agent に載る。片方だけはエラー。
    #[test]
    fn agent_is_declared_only_with_both_name_and_version() {
        let args = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        let cfg = parse_args(&args(&["--server", "wss://h", "--room", "r"]))
            .unwrap()
            .unwrap();
        assert_eq!(cfg.agent, None);
        let cfg = parse_args(&args(&[
            "--server",
            "wss://h",
            "--room",
            "r",
            "--agent-name",
            "ppo",
            "--agent-version",
            "v3",
        ]))
        .unwrap()
        .unwrap();
        let agent = cfg.agent.expect("agent");
        assert_eq!((agent.name.as_str(), agent.version.as_str()), ("ppo", "v3"));
        assert!(parse_args(&args(&[
            "--server",
            "wss://h",
            "--room",
            "r",
            "--agent-name",
            "ppo"
        ]))
        .is_err());
    }

    /// invalid_deck の deck_errors は 1 件 1 行で読める形になる。ほかのエラーは対象外。
    #[test]
    fn deck_errors_are_rendered_one_per_line() {
        let err = ErrorMsg {
            code: ErrorCode::InvalidDeck,
            message: "deck rejected".to_string(),
            related_request_id: None,
            fatal: true,
            deck_errors: Some(vec![
                DeckErrorDto::WrongSize {
                    actual: 59,
                    expected: 60,
                },
                DeckErrorDto::DuplicateExceeded {
                    slug: "ultra-ball".to_string(),
                    count: 5,
                    name: "ハイパーボール".to_string(),
                    slugs: vec!["ultra-ball".to_string()],
                },
            ]),
        };
        assert_eq!(
            format_deck_errors(&err).unwrap(),
            vec![
                "deck has 59 cards (must be 60)".to_string(),
                "too many copies of ハイパーボール: 5 (ultra-ball)".to_string(),
            ]
        );
        let other = ErrorMsg {
            code: ErrorCode::IllegalAction,
            deck_errors: None,
            ..err
        };
        assert!(format_deck_errors(&other).is_none());
    }

    #[test]
    fn parses_ws_url() {
        assert_eq!(
            parse_ws_server("ws://127.0.0.1:8765/x").unwrap(),
            ("127.0.0.1".to_string(), 8765, false)
        );
        assert_eq!(
            parse_ws_server("example.com:80").unwrap(),
            ("example.com".to_string(), 80, false)
        );
    }

    #[test]
    fn parses_wss_default_port() {
        // wss:// はポート省略で 443、secure=true。
        assert_eq!(
            parse_ws_server("wss://arena.ptcgtools.com").unwrap(),
            ("arena.ptcgtools.com".to_string(), 443, true)
        );
        // wss:// で明示ポートも可。
        assert_eq!(
            parse_ws_server("wss://arena.ptcgtools.com:8443/x").unwrap(),
            ("arena.ptcgtools.com".to_string(), 8443, true)
        );
    }

    #[test]
    fn ws_without_port_defaults_80() {
        assert_eq!(
            parse_ws_server("ws://host").unwrap(),
            ("host".to_string(), 80, false)
        );
    }
}
