//! WebSocket クライアント transport (tungstenite 直叩き、engine 非依存)。
//!
//! 本体 `engine-runtime::websocket` のクライアント経路 (`connect_ws_tcp` +
//! `send_client` / `recv_server`) を最小化したもの。`ws://` (平文) と `wss://` (TLS、rustls +
//! OS ルート証明書) の両方で `HOST:PORT/ai-battle/v1/connect` に繋ぎ、WS テキストフレーム
//! 1 = JSON 1 で送受信する。
//!
//! フレームレベル ping/pong は tungstenite が自動応答するので recv で読み飛ばす
//! (アプリ層の `ServerMessage::Ping` / `ClientMessage::Pong` とは別物)。Close は
//! [`TransportError::Closed`]。

use std::net::TcpStream;
use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};
use tungstenite::{
    client, client_tls,
    error::Error as WsError,
    handshake::{client::Request, HandshakeError, HandshakeRole},
    protocol::Message,
    stream::MaybeTlsStream,
    WebSocket,
};

use crate::wire::protocol::{ClientMessage, ServerMessage};

/// 接続先のエンドポイント path。
pub const CONNECT_PATH: &str = "/ai-battle/v1/connect";

/// TCP keepalive: 無通信がこの時間続いたら probe を撃ち始める。
const KEEPALIVE_IDLE: Duration = Duration::from_secs(20);
/// TCP keepalive probe の間隔。OS 既定の試行回数と合わせ、死んだソケットは概ね 1〜2 分で
/// エラー化する。健全だがサーバ待機キューで park 中の接続は相手 OS が probe に応答するので切れない。
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// transport エラー (bot は `Unexpected` のみ構築する)。
#[derive(Debug)]
pub enum TransportError {
    Io(std::io::Error),
    Closed,
    Unexpected(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Closed => write!(f, "connection closed"),
            Self::Unexpected(s) => write!(f, "unexpected: {s}"),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<std::io::Error> for TransportError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for TransportError {
    fn from(e: serde_json::Error) -> Self {
        Self::Unexpected(format!("json: {e}"))
    }
}

/// 同期 WebSocket クライアント (平文 / TLS 両対応)。
pub struct WsClient {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
}

impl WsClient {
    /// `host:port/ai-battle/v1/connect` に接続して WebSocket ハンドシェイクする。
    /// `secure=true` なら `wss://` (TLS、rustls + OS ルート証明書で証明書を検証)。
    ///
    /// # Errors
    /// TCP 接続失敗 / TLS ハンドシェイク失敗 (証明書不正等) / WebSocket ハンドシェイク失敗。
    pub fn connect(host: &str, port: u16, secure: bool) -> Result<Self, TransportError> {
        let stream = TcpStream::connect((host, port))?;
        // ハーフオープン (相手が RST/FIN を出さず消えた) ソケットで recv が永久ブロックするのを防ぐ。
        enable_tcp_keepalive(&stream);
        let scheme = if secure { "wss" } else { "ws" };
        // 既定ポート (wss=443 / ws=80) のときは Host/URI に :port を付けない
        // (TLS の証明書検証はホスト名で行われるため、bare host にする)。
        let default_port = if secure { 443 } else { 80 };
        let authority = if port == default_port {
            host.to_string()
        } else {
            format!("{host}:{port}")
        };
        let request = build_ws_request(scheme, &authority, CONNECT_PATH)?;
        let socket = if secure {
            install_crypto_provider();
            let (socket, _response) =
                client_tls(request, stream).map_err(handshake_err_to_transport)?;
            socket
        } else {
            let (socket, _response) = client(request, MaybeTlsStream::Plain(stream))
                .map_err(handshake_err_to_transport)?;
            socket
        };
        Ok(Self { socket })
    }

    /// `ClientMessage` (subscribe / response / choice / pong) を送る。
    ///
    /// # Errors
    /// 送信失敗。
    pub fn send(&mut self, msg: &ClientMessage) -> Result<(), TransportError> {
        let line = serde_json::to_string(msg)?;
        self.socket
            .send(Message::Text(line.into()))
            .map_err(ws_err_to_transport)
    }

    /// サーバからの `ServerMessage` を 1 つ受け取る。フレーム ping/pong は読み飛ばす。
    ///
    /// # Errors
    /// 受信失敗 / 切断 ([`TransportError::Closed`])。
    pub fn recv(&mut self) -> Result<ServerMessage, TransportError> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => return Ok(serde_json::from_str(text.as_str())?),
                Ok(Message::Binary(bytes)) => return Ok(serde_json::from_slice(&bytes)?),
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                Ok(Message::Close(_)) | Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                    return Err(TransportError::Closed);
                }
                Err(other) => return Err(ws_err_to_transport(other)),
            }
        }
    }
}

/// WebSocket アップグレード要求を組み立てる。サブプロトコルヘッダは本体 serve が negotiate
/// していないため付けない (付けるとハンドシェイクが失敗しうる)。
fn build_ws_request(scheme: &str, host: &str, path: &str) -> Result<Request, TransportError> {
    Request::builder()
        .method("GET")
        .uri(format!("{scheme}://{host}{path}"))
        .header("Host", host)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        )
        .body(())
        .map_err(|e| TransportError::Unexpected(format!("request build: {e}")))
}

/// rustls 0.23 の process-default CryptoProvider を 1 度だけ ring で設定する。
/// `client_tls` (tungstenite + rustls) はこの default を使う。
fn install_crypto_provider() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // 既に設定済みなら Err が返るが無視してよい (他クレートが設定した default を使う)。
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// OS の TCP keepalive を有効化する。健全だがサーバ待機キューで park 中 (serve が読んでいない)
/// 接続は相手 OS が probe に応答するので切られず、ハーフオープンで死んだ接続だけが一定時間後に
/// エラー化する。失敗しても致命ではない (keepalive 無しの従来挙動に戻るだけ) ので無視する。
fn enable_tcp_keepalive(stream: &TcpStream) {
    let ka = TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL);
    let _ = SockRef::from(stream).set_tcp_keepalive(&ka);
}

/// keepalive 失敗・相手消失で OS がソケットをエラー化したときの io エラー種別。
/// これらは「切断」として扱い、上位の再接続 / 再 subscribe 経路に載せる
/// (放置すると recv が永久ブロックして気付かず時間切れ負けになる)。
fn io_is_disconnect(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{
        BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected, TimedOut, UnexpectedEof,
    };
    matches!(
        e.kind(),
        ConnectionReset | ConnectionAborted | TimedOut | BrokenPipe | NotConnected | UnexpectedEof
    )
}

fn ws_err_to_transport(e: WsError) -> TransportError {
    match e {
        // keepalive が検知した死んだソケット等は Closed 扱いにして再接続させる。
        WsError::Io(io) if io_is_disconnect(&io) => TransportError::Closed,
        WsError::Io(io) => TransportError::Io(io),
        WsError::ConnectionClosed | WsError::AlreadyClosed => TransportError::Closed,
        other => TransportError::Unexpected(format!("ws: {other}")),
    }
}

fn handshake_err_to_transport<S: HandshakeRole>(e: HandshakeError<S>) -> TransportError {
    match e {
        HandshakeError::Failure(err) => ws_err_to_transport(err),
        HandshakeError::Interrupted(_) => {
            TransportError::Unexpected("handshake interrupted".to_string())
        }
    }
}

/// `ws://host:port` / `wss://host` を `(host, port, secure)` に分解する。
/// scheme が `wss://` なら `secure=true`。ポート省略時は既定 (wss=443 / ws=80) を補う。
///
/// # Errors
/// ポートが数でない / ホストが空。
pub fn parse_ws_server(s: &str) -> Result<(String, u16, bool), String> {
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
