//! `query` — `connect` の試合の記録 (`raw.jsonl`) から、番の行動の 1 つを選んでサーバに問い合わせる。
//!
//! ```text
//! query --server wss://arena.ptcgtools.com --log target/matches/<試合>/raw.jsonl --deck decks/dragapult-ex.yaml --list
//! query --server wss://arena.ptcgtools.com --log ... --deck ... [--request N] [--action K] [--opponent-deck PATH] [--seed S]
//! ```
//!
//! - `--list`: 記録の中の番の行動の `request` を番号つきで並べる (問い合わせはしない)
//! - `--request N`: `--list` の番号 (省くと最後の `request`)
//! - `--action K`: その `request` の `legal_actions` の `K` 番目 (0 始まり) を選んだ先を問い合わせる
//!   (省くと番の行動の候補が返る)
//! - `--opponent-deck PATH`: 相手のデッキの見立て (省くと自分のデッキ)
//!
//! サーバの返事 (`options_result` か `error`) を JSON で出す。形は `docs/protocol.md` の「Options query」。

use ptcg_dragapult_bots::deck::DeckList;
use ptcg_dragapult_bots::query::{options_query, QueryLog};
use ptcg_dragapult_bots::transport::{parse_ws_server, WsClient};
use ptcg_dragapult_bots::wire::action::Action;

fn main() {
    if let Err(e) = run() {
        eprintln!("[query] {e}");
        std::process::exit(1);
    }
}

#[derive(Default)]
struct Args {
    server: String,
    log: String,
    deck: String,
    opponent_deck: Option<String>,
    request: Option<usize>,
    action: Option<usize>,
    seed: u64,
    list: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        seed: 1,
        ..Args::default()
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} に値が要る"));
        match a.as_str() {
            "--server" => args.server = value()?,
            "--log" => args.log = value()?,
            "--deck" => args.deck = value()?,
            "--opponent-deck" => args.opponent_deck = Some(value()?),
            "--request" => {
                args.request = Some(value()?.parse().map_err(|e| format!("--request: {e}"))?)
            }
            "--action" => {
                args.action = Some(value()?.parse().map_err(|e| format!("--action: {e}"))?)
            }
            "--seed" => args.seed = value()?.parse().map_err(|e| format!("--seed: {e}"))?,
            "--list" => args.list = true,
            other => return Err(format!("知らない引数 {other:?}")),
        }
    }
    if args.log.is_empty() {
        return Err("--log PATH (connect の記録 raw.jsonl) が要る".to_string());
    }
    Ok(args)
}

/// デッキの 60 枚の slug。
fn deck_slugs(path: &str) -> Result<Vec<String>, String> {
    let deck = DeckList::load(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(deck
        .cards
        .iter()
        .flat_map(|e| std::iter::repeat(e.slug.clone()).take(usize::from(e.count)))
        .collect())
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let text = std::fs::read_to_string(&args.log).map_err(|e| format!("{}: {e}", args.log))?;
    let log = QueryLog::from_raw_log(&text)?;
    let requests = log.requests();
    if args.list {
        for (n, &at) in requests.iter().enumerate() {
            let m = &log.messages()[at];
            let actions = m["legal_actions"].as_array().map_or(0, Vec::len);
            println!(
                "[{n}] turn {} request {} ({actions} 個の行動)",
                m["state"]["turn"], m["request_id"]
            );
        }
        return Ok(());
    }
    if args.server.is_empty() || args.deck.is_empty() {
        return Err("--server URL と --deck PATH が要る".to_string());
    }
    let n = args.request.unwrap_or(requests.len().saturating_sub(1));
    let &at = requests.get(n).ok_or(format!(
        "request [{n}] が無い (記録にあるのは {} 個)",
        requests.len()
    ))?;
    let action: Option<Action> = match args.action {
        None => None,
        Some(k) => {
            let a = log.messages()[at]["legal_actions"]
                .get(k)
                .ok_or(format!("request [{n}] に行動 [{k}] が無い"))?;
            Some(
                serde_json::from_value(a.clone())
                    .map_err(|e| format!("行動 [{k}] を読めない: {e}"))?,
            )
        }
    };
    let my_deck = deck_slugs(&args.deck)?;
    let opponent_deck = args.opponent_deck.as_deref().map(deck_slugs).transpose()?;
    let input = log.input_at(
        at,
        &my_deck,
        opponent_deck.as_deref(),
        args.seed,
        action.as_ref(),
    )?;

    let (host, port, secure) = parse_ws_server(&args.server)?;
    let mut ws = WsClient::connect(&host, port, secure).map_err(|e| format!("接続: {e}"))?;
    ws.send(&options_query(format!("request-{n}"), input))
        .map_err(|e| format!("送信: {e}"))?;
    let reply = ws.recv().map_err(|e| format!("受信: {e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&reply).map_err(|e| e.to_string())?
    );
    Ok(())
}
