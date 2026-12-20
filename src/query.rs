//! 選択肢の問い合わせ (`options_query`) の入力を、試合で受け取ったメッセージから組み立てる。
//!
//! サーバは「`subscribed` から問い合わせたい番の行動の `request` までに受け取ったメッセージ」をそのまま
//! 並べた入力 (`wire`) を受け付け、その `request` の時点の局面を作って候補を返す。[`QueryLog`] は受け取った
//! メッセージを順に覚え、好きな `request` の時点の入力を作る。形は `docs/protocol.md` の「Options query」。
//!
//! 問い合わせは試合の接続とは別の接続で送る (接続の最初のメッセージを `options_query` にすると、その接続は
//! 問い合わせ専用になる)。試合・レーティング・記録には何も書かれない。

use serde_json::{json, Value};

use crate::wire::action::Action;
use crate::wire::event::EventDto;
use crate::wire::protocol::{ClientMessage, OptionsQueryMsg, ServerMessage};

/// 試合で受け取ったメッセージの記録。
#[derive(Debug, Clone, Default)]
pub struct QueryLog {
    messages: Vec<Value>,
}

impl QueryLog {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 受け取ったメッセージを 1 つ覚える (受け取った順に、全部渡す)。このクライアントが知らない event
    /// ([`EventDto::Unknown`]) は中身を読めていないので覚えない (受け取った JSON をそのまま覚えるなら
    /// [`Self::push_json`])。
    pub fn push(&mut self, msg: &ServerMessage) {
        if matches!(msg, ServerMessage::Event(e) if e.event == EventDto::Unknown) {
            return;
        }
        if let Ok(v) = serde_json::to_value(msg) {
            self.messages.push(v);
        }
    }

    /// 受け取ったメッセージの JSON をそのまま 1 つ覚える (`connect` の記録 `raw.jsonl` の `msg` 等)。
    pub fn push_json(&mut self, msg: Value) {
        self.messages.push(msg);
    }

    /// `connect` の記録 (`raw.jsonl`: 1 行 `{"t":"recv"|"send","msg":{...}}`) から、受け取ったメッセージを読む。
    ///
    /// # Errors
    /// JSON として読めない行がある (行の番号を返す)。
    pub fn from_raw_log(text: &str) -> Result<Self, String> {
        let mut log = Self::new();
        for (i, line) in text
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
        {
            let row: Value =
                serde_json::from_str(line).map_err(|e| format!("{} 行目: {e}", i + 1))?;
            if row["t"] == "recv" {
                log.push_json(row["msg"].clone());
            }
        }
        Ok(log)
    }

    /// 覚えたメッセージ。
    #[must_use]
    pub fn messages(&self) -> &[Value] {
        &self.messages
    }

    /// 番の行動の `request` (送り直された `resent` を除く) の、覚えたメッセージの中の位置 (受け取った順)。
    #[must_use]
    pub fn requests(&self) -> Vec<usize> {
        self.messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m["type"] == "request" && m["resent"] != true)
            .map(|(i, _)| i)
            .collect()
    }

    /// 位置 `at` の `request` の時点の問い合わせの入力 (`input`)。`action` はその `request` の
    /// `legal_actions` の 1 つ (試合の番号のまま)。`None` なら番の行動の候補が返る。
    ///
    /// `my_deck` は持参した 60 枚の slug、`opponent_deck` は相手のデッキの見立て (`None` なら `my_deck`)。
    /// `seed` は見えない場所への配り方と、そこから先の乱数の種。
    ///
    /// # Errors
    /// 位置 `at` が `request` でない。
    pub fn input_at(
        &self,
        at: usize,
        my_deck: &[String],
        opponent_deck: Option<&[String]>,
        seed: u64,
        action: Option<&Action>,
    ) -> Result<Value, String> {
        if self
            .messages
            .get(at)
            .map_or(true, |m| m["type"] != "request")
        {
            return Err(format!("{at} 番目のメッセージは request でない"));
        }
        let mut wire =
            json!({ "messages": &self.messages[..=at], "my_deck": my_deck, "seed": seed });
        if let Some(deck) = opponent_deck {
            wire["opponent_deck"] = json!(deck);
        }
        let mut input = json!({ "wire": wire });
        if let Some(action) = action {
            input["action"] = serde_json::to_value(action).map_err(|e| e.to_string())?;
        }
        Ok(input)
    }
}

/// 問い合わせのメッセージにする。
#[must_use]
pub fn options_query(query_id: impl Into<String>, input: Value) -> ClientMessage {
    ClientMessage::OptionsQuery(OptionsQueryMsg {
        query_id: query_id.into(),
        input,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, resent: bool) -> Value {
        json!({ "type": "request", "request_id": id, "resent": resent })
    }

    #[test]
    fn input_at_takes_messages_up_to_the_request() {
        let mut log = QueryLog::new();
        log.push_json(json!({ "type": "subscribed" }));
        log.push_json(request("r1", false));
        log.push_json(json!({ "type": "event", "kind": "turn_end" }));
        log.push_json(request("r1", true));
        log.push_json(request("r2", false));
        assert_eq!(log.requests(), vec![1, 4], "送り直しは除く");
        let deck = vec!["dreepy".to_string()];
        let input = log
            .input_at(1, &deck, None, 7, Some(&Action::EndTurn))
            .unwrap();
        assert_eq!(input["wire"]["messages"].as_array().unwrap().len(), 2);
        assert_eq!(input["wire"]["seed"], 7);
        assert!(
            input["wire"].get("opponent_deck").is_none(),
            "省くと自分のデッキ"
        );
        assert_eq!(input["action"]["id"], "end_turn");
        assert!(
            log.input_at(2, &deck, None, 7, None).is_err(),
            "request でない"
        );
    }

    #[test]
    fn raw_log_keeps_only_received_messages() {
        let text = "{\"t\":\"send\",\"msg\":{\"type\":\"subscribe\"}}\n{\"t\":\"recv\",\"msg\":{\"type\":\"subscribed\"}}\n\n";
        let log = QueryLog::from_raw_log(text).unwrap();
        assert_eq!(log.messages(), &[json!({ "type": "subscribed" })]);
    }

    #[test]
    fn options_query_message_shape() {
        let v = serde_json::to_value(options_query("q1", json!({ "wire": {} }))).unwrap();
        assert_eq!(
            v,
            json!({ "type": "options_query", "query_id": "q1", "input": { "wire": {} } })
        );
    }
}
