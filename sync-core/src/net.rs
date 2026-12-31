//! The service over HTTP (sync/src/index.js, account.js), and the connection that brings news.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

use crate::engine::{Answer, Fail, Page, Service, Wire};
use crate::pair::Answer as PairAnswer;
use crate::store::Kind;

/// The line over which computers hear of news is tested this often; no answer: it is dead.
const PING: Duration = Duration::from_secs(45);
const ANSWER: Duration = Duration::from_secs(60);
/// 10 MB over a slow line.
const PICTURE: Duration = Duration::from_secs(900);

pub struct Http {
    pub url: String,
    client: reqwest::Client,
    runtime: Runtime,
    pub token: String,
    pub account: String,
    /// Clicks that wait while a picture is on its way.
    pub clicks: Arc<AtomicUsize>,
}

/// GET /v1/state.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub email: Option<String>,
    pub member: bool,
    pub signed_in_until: i64,
    pub account: Option<String>,
    pub key: Option<String>,
    pub head: u64,
    pub roster: Option<String>,
    pub roster_version: u64,
    pub computers: Vec<Seen>,
    pub seals: Vec<Seal>,
    pub pair: Option<PairView>,
    pub asking: Vec<PairView>,
}

/// A computer that is in, as the service sees it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub id: String,
    pub name: String,
    pub seen: i64,
    pub online: bool,
    pub signed_out: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Seal {
    pub key: String,
    pub sender: String,
    pub body: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PairView {
    pub computer: String,
    pub step: String,
    pub helper: Option<String>,
    pub asked: Asked,
    pub answer: Option<NamedAnswer>,
    pub reveal: Option<Reveal>,
    pub seal: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asked {
    pub commit: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct NamedAnswer {
    pub name: String,
    #[serde(flatten)]
    pub answer: PairAnswer,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Reveal {
    #[serde(rename = "pub")]
    pub public: String,
    pub nonce: String,
}

impl Http {
    pub fn new(url: &str, agent: &str) -> Result<Self, String> {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            // Deprecated for its missing post-quantum key exchange; the whole app is on ring.
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        // Nothing here is ever sent to an address a redirect names.
        let client = reqwest::Client::builder()
            .user_agent(agent)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("sync-net").enable_all().build().map_err(|e| e.to_string())?;
        Ok(Http { url: url.trim_end_matches('/').into(), client, runtime, token: String::new(), account: String::new(), clicks: Arc::default() })
    }

    fn send(&self, method: reqwest::Method, path: &str, body: Option<Vec<u8>>) -> Result<Vec<u8>, Fail> {
        let mut r = self.client.request(method, format!("{}/v1/{path}", self.url)).header("x-account", &self.account);
        if !self.token.is_empty() {
            r = r.bearer_auth(&self.token);
        }
        if let Some(b) = body {
            r = r.body(b);
        }
        let picture = path.starts_with("pictures/");
        r = r.timeout(if picture { PICTURE } else { ANSWER });
        let clicked = async {
            while !(picture && self.clicks.load(Ordering::SeqCst) > 0) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        let work = async {
            let offline = |e: reqwest::Error| Fail::Offline(e.without_url().to_string());
            let answer = r.send().await.map_err(offline)?;
            let status = answer.status();
            let bytes = answer.bytes().await.map_err(offline)?.to_vec();
            if status.is_success() {
                return Ok(bytes);
            }
            let code = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| Some(v.get("error")?.as_str()?.to_string()));
            Err(match code {
                // A proxy or an outage page: not the service's own answer.
                None => Fail::Offline(format!("answered {}", status.as_u16())),
                Some(_) if status.is_server_error() && status.as_u16() != 507 => Fail::Offline(format!("answered {}", status.as_u16())),
                Some(c) if c == "old-key" => Fail::Moved,
                Some(c) => Fail::Refused(c),
            })
        };
        self.runtime.block_on(async {
            tokio::select! {
                done = work => done,
                () = clicked => Err(Fail::Later),
            }
        })
    }

    fn read<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Fail> {
        serde_json::from_slice(bytes).map_err(|e| Fail::Offline(format!("an answer that cannot be read: {e}")))
    }

    pub fn post(&self, path: &str, body: Value) -> Result<Value, Fail> {
        Self::read(&self.send(reqwest::Method::POST, path, Some(body.to_string().into_bytes()))?)
    }

    pub fn state(&self) -> Result<State, Fail> {
        Self::read(&self.send(reqwest::Method::GET, "state", None)?)
    }

    /// Stays connected and calls `news` for every message, also after each new connection. Ends
    /// when the service closes for good (removed, signed out) or the handle is aborted.
    pub fn listen<T: Send + 'static>(&self, to: Sender<T>, news: impl Fn() -> T + Send + Sync + 'static) -> tokio::task::JoinHandle<()> {
        let url = format!("{}/v1/socket", self.url.replacen("http", "ws", 1));
        let (token, account) = (self.token.clone(), self.account.clone());
        self.runtime.spawn(async move {
            let mut wait = 2;
            loop {
                if let Some(end) = connected(&url, &token, &account, || to.send(news()).is_ok()).await {
                    if end {
                        let _ = to.send(news());
                        return;
                    }
                    wait = 2;
                }
                tokio::time::sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(300);
            }
        })
    }
}

/// One connection. None: it never stood; Some(true): the service ended it for good.
async fn connected(url: &str, token: &str, account: &str, news: impl Fn() -> bool + Sync) -> Option<bool> {
    let mut request = url.into_client_request().ok()?;
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse().ok()?);
    request.headers_mut().insert("x-account", account.parse().ok()?);
    let (ws, _) = tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async(request)).await.ok()?.ok()?;
    let (mut out, mut inbound) = ws.split();
    let mut asked = false;
    loop {
        match tokio::time::timeout(PING, inbound.next()).await {
            Err(_) if asked => return Some(false),
            Err(_) => {
                asked = true;
                if out.send(Message::text("ping")).await.is_err() {
                    return Some(false);
                }
            }
            Ok(Some(Ok(Message::Text(t)))) => {
                asked = false;
                if t.as_str() != "pong" && !news() {
                    return Some(true);
                }
            }
            Ok(Some(Ok(Message::Close(c)))) => return Some(c.is_some_and(|c| [4000, 4001].contains(&u16::from(c.code)))),
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(_)) | None) => return Some(false),
        }
    }
}

impl Service for Http {
    fn changes(&mut self, kind: Kind, since: i64) -> Result<Page, Fail> {
        Self::read(&self.send(reqwest::Method::GET, &format!("changes?since={since}&kind={}", kind.code()), None)?)
    }

    fn push(&mut self, key: &str, items: &[Wire]) -> Result<Vec<Answer>, Fail> {
        let r = self.post("items", json!({ "key": key, "items": items }))?;
        let answers = r.get("answers").and_then(Value::as_array).ok_or(Fail::Offline("no answers".into()))?;
        answers
            .iter()
            .map(|a| {
                Ok(if a.get("seq").is_some() {
                    Answer::Taken
                } else if a.get("missing").is_some() {
                    Answer::MissingPicture
                } else if a.get("full").is_some() {
                    Answer::Full
                } else if let Some(c) = a.get("conflict") {
                    Answer::Conflict(serde_json::from_value(c.clone()).map_err(|e| Fail::Offline(e.to_string()))?)
                } else {
                    return Err(Fail::Offline("an unknown answer".into()));
                })
            })
            .collect()
    }

    fn put_picture(&mut self, id: &str, locked: Vec<u8>) -> Result<(), Fail> {
        self.send(reqwest::Method::PUT, &format!("pictures/{id}"), Some(locked)).map(|_| ())
    }

    fn get_picture(&mut self, id: &str) -> Result<Option<Vec<u8>>, Fail> {
        match self.send(reqwest::Method::GET, &format!("pictures/{id}"), None) {
            Ok(b) => Ok(Some(b)),
            Err(Fail::Refused(c)) if c == "no-picture" => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn busy(&self) -> bool {
        self.clicks.load(Ordering::SeqCst) > 0
    }
}
