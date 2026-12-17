//! 방송 플랫폼 연동: 로그인, 제목·카테고리 넣기, 스트림 키 받기, 시청자 수, 채팅 창.
//!
//! 각 플랫폼이 공개한 공식 API 만 쓴다. 앱 등록값(클라이언트 ID·시크릿)은 사용자가 플랫폼
//! 개발자 콘솔에서 받아 넣는다. 로그인은 사용자의 브라우저에서 하고, 이 프로그램은 비밀번호를
//! 보지 않는다. 시크릿과 토큰은 `win::protect` 로 잠가서 저장하고 화면에 보내지 않는다.
//!
//! - 트위치: 기기 코드 방식(브라우저에 코드를 넣는다). Helix API.
//! - 유튜브: 데스크톱 앱 방식(브라우저 → 이 PC 의 포트로 돌아온다). YouTube Data API v3.
//! - 치지직: 네이버 치지직 Open API. 시청자 수를 주는 공식 API 가 없다.
//! - SOOP: 스트림 키·제목을 주는 공식 API 가 없다. 채팅 창만 연다.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use studio_engine::Layout;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::settings::Target;
use crate::{blocking, http, target_views, text, win, with_settings, AppState, Reply, TargetView};

const PORT: u16 = 18195;
const REDIRECT: &str = "http://localhost:18195/callback";
/// 브라우저에서 로그인을 마칠 때까지 기다리는 시간.
const LOGIN_WAIT: Duration = Duration::from_secs(180);

const TWITCH_SCOPES: &str = "channel:manage:broadcast channel:read:stream_key";
const YOUTUBE_SCOPE: &str = "https://www.googleapis.com/auth/youtube";
const CHZZK_API: &str = "https://openapi.chzzk.naver.com";
const YOUTUBE_API: &str = "https://www.googleapis.com/youtube/v3";
const TWITCH_API: &str = "https://api.twitch.tv/helix";

/// 한 번에 한 로그인만 기다린다.
static LOGIN: Mutex<()> = Mutex::new(());

/// 설정 파일에 남기는 플랫폼별 값. `secret`, `access`, `refresh` 는 잠근 값이다.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct PlatformConf {
    pub client_id: String,
    pub secret: String,
    pub access: String,
    pub refresh: String,
    /// 접근 토큰이 끝나는 때(유닉스 초). 0 이면 모른다.
    pub expires: i64,
    /// 화면에 보여 줄 계정 이름.
    pub account: String,
    /// 플랫폼이 쓰는 계정 번호(트위치 사용자 번호, 유튜브·치지직 채널 번호).
    pub account_id: String,
    /// 주소에 들어가는 계정 이름(트위치 로그인 이름).
    pub login: String,
    /// 마지막으로 만든 방송 번호(유튜브). 채팅 창 주소에 쓴다.
    pub last_id: String,
}

#[derive(Serialize, Clone, Copy)]
pub struct Features {
    title: bool,
    category: bool,
    key: bool,
    viewers: bool,
    chat: bool,
}

struct Spec {
    id: &'static str,
    name: &'static str,
    needs_secret: bool,
    redirect: &'static str,
    help_url: &'static str,
    features: Features,
    note: &'static str,
}

const SPECS: [Spec; 4] = [
    Spec {
        id: "youtube",
        name: "유튜브",
        needs_secret: true,
        redirect: REDIRECT,
        help_url: "https://console.cloud.google.com/apis/credentials",
        features: Features { title: true, category: true, key: true, viewers: true, chat: true },
        note: "Google Cloud 에서 YouTube Data API v3 를 켜고 OAuth 클라이언트를 '데스크톱 앱' 유형으로 만들어 ID 와 시크릿을 넣습니다(이 유형은 리디렉션 주소를 따로 등록하지 않아도 됩니다). '방송 정보 적용'은 공개 방송을 새로 만들고, 송출을 시작하면 자동으로 방송이 켜집니다.",
    },
    Spec {
        id: "twitch",
        name: "트위치",
        needs_secret: false,
        redirect: REDIRECT,
        help_url: "https://dev.twitch.tv/console/apps",
        features: Features { title: true, category: true, key: true, viewers: true, chat: true },
        note: "트위치 개발자 콘솔에서 앱을 '공개(Public)' 유형으로 등록하고 클라이언트 ID 를 넣습니다. 로그인할 때 브라우저에 코드를 넣습니다.",
    },
    Spec {
        id: "chzzk",
        name: "치지직",
        needs_secret: true,
        redirect: REDIRECT,
        help_url: "https://developers.chzzk.naver.com/application",
        features: Features { title: true, category: true, key: true, viewers: false, chat: true },
        note: "치지직 개발자 센터에서 앱을 등록할 때 로그인 리디렉션 URL 에 아래 주소를 넣고, '방송 설정 조회·변경'과 '스트림 키 조회' 권한을 켭니다. 시청자 수는 공식 API 가 없어 보여 주지 못합니다.",
    },
    Spec {
        id: "soop",
        name: "SOOP",
        needs_secret: false,
        redirect: "",
        help_url: "https://dashboard.sooplive.co.kr/",
        features: Features { title: false, category: false, key: false, viewers: false, chat: true },
        note: "SOOP 은 스트림 키와 방송 제목을 주는 공식 API 가 없습니다. 클라이언트 ID 칸에 방송국 아이디를 넣으면 채팅 창을 열 수 있습니다. 스트림 키는 대시보드에서 복사해 송출 대상에 붙여 넣어 주세요.",
    },
];

fn spec(id: &str) -> anyhow::Result<&'static Spec> {
    SPECS.iter().find(|s| s.id == id).ok_or_else(|| anyhow!("모르는 플랫폼입니다: {id}"))
}

#[derive(Serialize)]
pub struct PlatformView {
    id: &'static str,
    name: &'static str,
    client_id: String,
    has_secret: bool,
    needs_secret: bool,
    connected: bool,
    account: String,
    redirect: &'static str,
    help_url: &'static str,
    features: Features,
    note: &'static str,
}

fn connected(id: &str, c: &PlatformConf) -> bool {
    if id == "soop" {
        !c.client_id.is_empty()
    } else {
        !c.access.is_empty()
    }
}

fn views(app: &AppHandle) -> Reply<Vec<PlatformView>> {
    let state = app.state::<AppState>();
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(SPECS
        .iter()
        .map(|s| {
            let c = guard.platforms.get(s.id).cloned().unwrap_or_default();
            PlatformView {
                id: s.id,
                name: s.name,
                has_secret: !c.secret.is_empty(),
                needs_secret: s.needs_secret,
                connected: connected(s.id, &c),
                account: if s.id == "soop" { c.client_id.clone() } else { c.account.clone() },
                client_id: c.client_id,
                redirect: s.redirect,
                help_url: s.help_url,
                features: s.features,
                note: s.note,
            }
        })
        .collect())
}

fn conf(app: &AppHandle, id: &str) -> anyhow::Result<PlatformConf> {
    let state = app.state::<AppState>();
    let guard = state.settings.lock().map_err(|_| anyhow!("설정 잠금이 깨졌습니다."))?;
    Ok(guard.platforms.get(id).cloned().unwrap_or_default())
}

fn update(app: &AppHandle, id: &str, f: impl FnOnce(&mut PlatformConf)) -> anyhow::Result<()> {
    let state = app.state::<AppState>();
    with_settings(&state, |s| {
        f(s.platforms.entry(id.to_string()).or_default());
        Ok(())
    })
    .map_err(|e| anyhow!(e))
}

fn seal(plain: &str) -> anyhow::Result<String> {
    win::protect(plain).ok_or_else(|| anyhow!("값을 안전하게 저장하지 못했습니다."))
}

fn unseal(sealed: &str) -> anyhow::Result<String> {
    win::unprotect(sealed).ok_or_else(|| anyhow!("저장해 둔 값을 읽지 못했습니다. 다시 로그인해 주세요."))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn store_tokens(app: &AppHandle, id: &str, access: &str, refresh: Option<&str>, expires_in: i64) -> anyhow::Result<()> {
    let access = seal(access)?;
    let refresh = refresh.filter(|r| !r.is_empty()).map(seal).transpose()?;
    update(app, id, |c| {
        c.access = access;
        if let Some(refresh) = refresh {
            c.refresh = refresh;
        }
        c.expires = if expires_in > 0 { now() + expires_in } else { 0 };
    })
}

/// 서버가 돌려준 오류 글. 토큰 같은 것은 들어 있지 않다.
fn reason(v: &Value) -> String {
    [&v["message"], &v["error"]["message"], &v["error_description"], &v["error"]]
        .into_iter()
        .find_map(|m| m.as_str().filter(|s| !s.is_empty()))
        .unwrap_or("이유를 알려 주지 않았습니다")
        .chars()
        .take(200)
        .collect()
}

fn checked(name: &str, resp: http::Response) -> anyhow::Result<Value> {
    let body = resp.json();
    if !resp.ok() {
        if resp.status == 401 {
            bail!("{name} 로그인이 끝났습니다. 다시 로그인해 주세요.");
        }
        bail!("{name} 이(가) 요청을 받아 주지 않았습니다({}): {}", resp.status, reason(&body));
    }
    Ok(body)
}

fn refresh(app: &AppHandle, id: &str, c: &PlatformConf) -> anyhow::Result<()> {
    if c.refresh.is_empty() {
        bail!("로그인이 끝났습니다. 다시 로그인해 주세요.");
    }
    let name = spec(id)?.name;
    let token = unseal(&c.refresh)?;
    let secret = if c.secret.is_empty() { String::new() } else { unseal(&c.secret)? };
    match id {
        "twitch" => {
            let mut pairs = vec![
                ("client_id", c.client_id.as_str()),
                ("grant_type", "refresh_token"),
                ("refresh_token", token.as_str()),
            ];
            if !secret.is_empty() {
                pairs.push(("client_secret", secret.as_str()));
            }
            let v = checked(name, http::post_form("https://id.twitch.tv/oauth2/token", &[], &pairs)?)?;
            store_tokens(app, id, v["access_token"].as_str().unwrap_or_default(), v["refresh_token"].as_str(), v["expires_in"].as_i64().unwrap_or(0))
        }
        "youtube" => {
            let v = checked(
                name,
                http::post_form(
                    "https://oauth2.googleapis.com/token",
                    &[],
                    &[
                        ("client_id", c.client_id.as_str()),
                        ("client_secret", secret.as_str()),
                        ("grant_type", "refresh_token"),
                        ("refresh_token", token.as_str()),
                    ],
                )?,
            )?;
            store_tokens(app, id, v["access_token"].as_str().unwrap_or_default(), None, v["expires_in"].as_i64().unwrap_or(0))
        }
        "chzzk" => {
            let v = checked(
                name,
                http::send_json(
                    "POST",
                    &format!("{CHZZK_API}/auth/v1/token"),
                    &[],
                    &json!({
                        "grantType": "refresh_token",
                        "refreshToken": token,
                        "clientId": c.client_id,
                        "clientSecret": secret,
                    }),
                )?,
            )?;
            let v = &v["content"];
            store_tokens(app, id, v["accessToken"].as_str().unwrap_or_default(), v["refreshToken"].as_str(), v["expiresIn"].as_i64().unwrap_or(0))
        }
        _ => bail!("이 플랫폼은 로그인을 쓰지 않습니다."),
    }
}

/// 쓸 수 있는 접근 토큰. 끝나 가면 새로 받는다.
fn bearer(app: &AppHandle, id: &str) -> anyhow::Result<(String, PlatformConf)> {
    let mut c = conf(app, id)?;
    if c.access.is_empty() {
        bail!("먼저 {} 에 로그인해 주세요.", spec(id)?.name);
    }
    if c.expires != 0 && now() + 60 >= c.expires {
        refresh(app, id, &c)?;
        c = conf(app, id)?;
    }
    Ok((unseal(&c.access)?, c))
}

/// 로그인한 계정으로 플랫폼 API 를 부른다.
fn api(app: &AppHandle, id: &str, method: &str, url: &str, body: Option<&Value>) -> anyhow::Result<Value> {
    let (token, c) = bearer(app, id)?;
    let auth = format!("Bearer {token}");
    let mut headers = vec![("Authorization", auth.as_str()), ("Accept", "application/json")];
    if id == "twitch" {
        headers.push(("Client-Id", c.client_id.as_str()));
    }
    let resp = match body {
        Some(body) => http::send_json(method, url, &headers, body)?,
        None => http::request(method, url, &headers, None, http::JSON_LIMIT)?,
    };
    checked(spec(id)?.name, resp)
}

// ── 로그인 ────────────────────────────────────────────────────────────

fn announce(app: &AppHandle, id: &str, url: &str, code: &str) {
    let _ = app.emit("platform-login", json!({ "id": id, "url": url, "code": code }));
    win::open_url(url);
}

fn page(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>HooK Live</title>\
         <body style=\"font-family:sans-serif;text-align:center;padding-top:20vh\">\
         <h2>HooK Live</h2><p>{message}</p></body>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// 돌아온 요청 하나를 읽는다. 로그인 결과가 아니면 `None`.
fn read_callback(mut stream: TcpStream, state: &str) -> Option<anyhow::Result<String>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while buf.len() < 16 * 1024 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let target = head.lines().next()?.strip_prefix("GET ")?.split(' ').next()?.to_string();
    let Some(query) = target.strip_prefix("/callback?") else {
        page(&mut stream, "404 Not Found", "여기에는 볼 것이 없습니다.");
        return None;
    };
    let params: HashMap<String, String> = query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (http::dec(k), http::dec(v)))
        .collect();
    if params.get("state").map(String::as_str) != Some(state) {
        page(&mut stream, "400 Bad Request", "이 프로그램이 보낸 로그인 요청이 아닙니다.");
        return None;
    }
    match params.get("code").filter(|c| !c.is_empty()) {
        Some(code) => {
            page(&mut stream, "200 OK", "연결했습니다. 이 창을 닫고 HooK Live 로 돌아가세요.");
            Some(Ok(code.clone()))
        }
        None => {
            page(&mut stream, "200 OK", "로그인을 마치지 못했습니다. HooK Live 에서 다시 시도해 주세요.");
            Some(Err(anyhow!("로그인을 취소했거나 동의하지 않았습니다.")))
        }
    }
}

/// 브라우저를 열고, 로그인을 마친 브라우저가 이 PC 의 포트로 돌아올 때까지 기다린다.
fn wait_code(app: &AppHandle, id: &str, url: &str, state: &str) -> anyhow::Result<String> {
    let v4 = TcpListener::bind(("127.0.0.1", PORT))
        .map_err(|_| anyhow!("다른 프로그램이 {PORT} 포트를 쓰고 있어 로그인 결과를 받을 수 없습니다."))?;
    // 브라우저가 localhost 를 IPv6 로 먼저 찾는 PC 도 있다. 안 열려도 괜찮다.
    let v6 = TcpListener::bind(("::1", PORT)).ok();
    let listeners: Vec<&TcpListener> = std::iter::once(&v4).chain(v6.as_ref()).collect();
    for l in &listeners {
        l.set_nonblocking(true)?;
    }
    announce(app, id, url, "");
    let until = Instant::now() + LOGIN_WAIT;
    while Instant::now() < until {
        for l in &listeners {
            if let Ok((stream, _)) = l.accept() {
                if let Some(result) = read_callback(stream, state) {
                    return result;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("로그인 대기 시간이 지났습니다.")
}

fn random_token(len: usize) -> anyhow::Result<String> {
    Ok(win::base64url(&win::random_bytes(len).ok_or_else(|| anyhow!("난수를 만들지 못했습니다."))?))
}

fn twitch_login(app: &AppHandle, c: &PlatformConf) -> anyhow::Result<()> {
    let name = "트위치";
    let v = checked(
        name,
        http::post_form(
            "https://id.twitch.tv/oauth2/device",
            &[],
            &[("client_id", c.client_id.as_str()), ("scopes", TWITCH_SCOPES)],
        )?,
    )?;
    let device = v["device_code"].as_str().ok_or_else(|| anyhow!("트위치가 기기 코드를 주지 않았습니다."))?;
    let url = v["verification_uri"].as_str().unwrap_or("https://www.twitch.tv/activate");
    announce(app, "twitch", url, v["user_code"].as_str().unwrap_or_default());
    let step = Duration::from_secs(v["interval"].as_u64().unwrap_or(5).clamp(2, 15));
    let wait = Duration::from_secs(v["expires_in"].as_u64().unwrap_or(180)).min(LOGIN_WAIT);
    let until = Instant::now() + wait;
    let token = loop {
        if Instant::now() >= until {
            bail!("로그인 대기 시간이 지났습니다.");
        }
        std::thread::sleep(step);
        let resp = http::post_form(
            "https://id.twitch.tv/oauth2/token",
            &[],
            &[
                ("client_id", c.client_id.as_str()),
                ("scopes", TWITCH_SCOPES),
                ("device_code", device),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )?;
        let body = resp.json();
        if resp.ok() {
            break body;
        }
        let why = reason(&body);
        if !(why.contains("authorization_pending") || why.contains("slow_down")) {
            bail!("트위치 로그인을 마치지 못했습니다: {why}");
        }
    };
    store_tokens(
        app,
        "twitch",
        token["access_token"].as_str().unwrap_or_default(),
        token["refresh_token"].as_str(),
        token["expires_in"].as_i64().unwrap_or(0),
    )?;
    let me = api(app, "twitch", "GET", &format!("{TWITCH_API}/users"), None)?;
    let me = &me["data"][0];
    let (uid, login, shown) = (
        me["id"].as_str().unwrap_or_default().to_string(),
        me["login"].as_str().unwrap_or_default().to_string(),
        me["display_name"].as_str().unwrap_or_default().to_string(),
    );
    update(app, "twitch", |c| {
        c.account_id = uid;
        c.account = if shown.is_empty() { login.clone() } else { shown };
        c.login = login;
    })
}

fn youtube_login(app: &AppHandle, c: &PlatformConf) -> anyhow::Result<()> {
    let secret = unseal(&c.secret)?;
    let verifier = random_token(48)?;
    let challenge = win::base64url(
        &win::sha256(verifier.as_bytes()).ok_or_else(|| anyhow!("로그인 확인 값을 만들지 못했습니다."))?,
    );
    let state = random_token(18)?;
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?{}",
        http::form(&[
            ("client_id", c.client_id.as_str()),
            ("redirect_uri", REDIRECT),
            ("response_type", "code"),
            ("scope", YOUTUBE_SCOPE),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("access_type", "offline"),
            ("prompt", "consent"),
        ])
    );
    let code = wait_code(app, "youtube", &url, &state)?;
    let v = checked(
        "유튜브",
        http::post_form(
            "https://oauth2.googleapis.com/token",
            &[],
            &[
                ("code", code.as_str()),
                ("client_id", c.client_id.as_str()),
                ("client_secret", secret.as_str()),
                ("redirect_uri", REDIRECT),
                ("grant_type", "authorization_code"),
                ("code_verifier", verifier.as_str()),
            ],
        )?,
    )?;
    store_tokens(
        app,
        "youtube",
        v["access_token"].as_str().unwrap_or_default(),
        v["refresh_token"].as_str(),
        v["expires_in"].as_i64().unwrap_or(0),
    )?;
    let me = api(app, "youtube", "GET", &format!("{YOUTUBE_API}/channels?part=snippet&mine=true"), None)?;
    let me = &me["items"][0];
    let (cid, title) = (
        me["id"].as_str().unwrap_or_default().to_string(),
        me["snippet"]["title"].as_str().unwrap_or("유튜브 계정").to_string(),
    );
    update(app, "youtube", |c| {
        c.account_id = cid;
        c.account = title;
    })
}

fn chzzk_login(app: &AppHandle, c: &PlatformConf) -> anyhow::Result<()> {
    let secret = unseal(&c.secret)?;
    let state = random_token(18)?;
    let url = format!(
        "https://chzzk.naver.com/account-interlock?{}",
        http::form(&[
            ("clientId", c.client_id.as_str()),
            ("redirectUri", REDIRECT),
            ("state", state.as_str()),
        ])
    );
    let code = wait_code(app, "chzzk", &url, &state)?;
    let v = checked(
        "치지직",
        http::send_json(
            "POST",
            &format!("{CHZZK_API}/auth/v1/token"),
            &[],
            &json!({
                "grantType": "authorization_code",
                "clientId": c.client_id,
                "clientSecret": secret,
                "code": code,
                "state": state,
            }),
        )?,
    )?;
    let v = &v["content"];
    store_tokens(
        app,
        "chzzk",
        v["accessToken"].as_str().unwrap_or_default(),
        v["refreshToken"].as_str(),
        v["expiresIn"].as_i64().unwrap_or(0),
    )?;
    let me = api(app, "chzzk", "GET", &format!("{CHZZK_API}/open/v1/users/me"), None)?;
    let me = &me["content"];
    let (cid, name) = (
        me["channelId"].as_str().unwrap_or_default().to_string(),
        me["channelName"].as_str().unwrap_or("치지직 계정").to_string(),
    );
    update(app, "chzzk", |c| {
        c.account_id = cid;
        c.account = name;
    })
}

fn login(app: &AppHandle, id: &str) -> anyhow::Result<()> {
    let s = spec(id)?;
    if id == "soop" {
        win::open_url(s.help_url);
        return Ok(());
    }
    let _one = LOGIN.try_lock().map_err(|_| anyhow!("이미 다른 로그인을 기다리는 중입니다."))?;
    let c = conf(app, id)?;
    if c.client_id.is_empty() {
        bail!("먼저 {} 클라이언트 ID 를 넣어 주세요.", s.name);
    }
    if s.needs_secret && c.secret.is_empty() {
        bail!("먼저 {} 클라이언트 시크릿을 넣어 주세요.", s.name);
    }
    let result = match id {
        "twitch" => twitch_login(app, &c),
        "youtube" => youtube_login(app, &c),
        _ => chzzk_login(app, &c),
    };
    if result.is_err() {
        // 토큰만 받고 계정을 읽지 못한 반쪽 로그인을 남기지 않는다.
        let _ = update(app, id, forget);
    }
    result
}

fn forget(c: &mut PlatformConf) {
    c.access.clear();
    c.refresh.clear();
    c.expires = 0;
    c.account.clear();
    c.account_id.clear();
    c.login.clear();
    c.last_id.clear();
}

// ── 방송 정보 ─────────────────────────────────────────────────────────

#[derive(Serialize, Default)]
pub struct Info {
    title: String,
    category_id: String,
    category_name: String,
    live: bool,
    viewers: u64,
}

fn count(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
}

/// 지금 켜져 있는 유튜브 방송(번호, 제목).
fn youtube_active(app: &AppHandle) -> anyhow::Result<Option<(String, String)>> {
    let v = api(
        app,
        "youtube",
        "GET",
        &format!("{YOUTUBE_API}/liveBroadcasts?part=snippet&broadcastStatus=active&broadcastType=all&maxResults=1"),
        None,
    )?;
    let item = &v["items"][0];
    Ok(item["id"].as_str().map(|id| (id.to_string(), item["snippet"]["title"].as_str().unwrap_or_default().to_string())))
}

fn info(app: &AppHandle, id: &str) -> anyhow::Result<Info> {
    match id {
        "twitch" => {
            let c = conf(app, id)?;
            let ch = api(app, id, "GET", &format!("{TWITCH_API}/channels?broadcaster_id={}", http::enc(&c.account_id)), None)?;
            let st = api(app, id, "GET", &format!("{TWITCH_API}/streams?user_id={}", http::enc(&c.account_id)), None)?;
            let (ch, st) = (&ch["data"][0], &st["data"][0]);
            Ok(Info {
                title: ch["title"].as_str().unwrap_or_default().into(),
                category_id: ch["game_id"].as_str().unwrap_or_default().into(),
                category_name: ch["game_name"].as_str().unwrap_or_default().into(),
                live: st.is_object(),
                viewers: count(&st["viewer_count"]),
            })
        }
        "youtube" => {
            let Some((bid, title)) = youtube_active(app)? else {
                return Ok(Info::default());
            };
            let v = api(
                app,
                id,
                "GET",
                &format!("{YOUTUBE_API}/videos?part=snippet,liveStreamingDetails&id={}", http::enc(&bid)),
                None,
            )?;
            let item = &v["items"][0];
            Ok(Info {
                title,
                category_id: item["snippet"]["categoryId"].as_str().unwrap_or_default().into(),
                category_name: String::new(),
                live: true,
                viewers: count(&item["liveStreamingDetails"]["concurrentViewers"]),
            })
        }
        "chzzk" => {
            let v = api(app, id, "GET", &format!("{CHZZK_API}/open/v1/lives/setting"), None)?;
            let v = &v["content"];
            let cat = &v["category"];
            let cid = cat["categoryId"].as_str().unwrap_or_default();
            Ok(Info {
                title: v["defaultLiveTitle"].as_str().unwrap_or_default().into(),
                category_id: if cid.is_empty() {
                    String::new()
                } else {
                    format!("{}:{cid}", cat["categoryType"].as_str().unwrap_or_default())
                },
                category_name: cat["categoryValue"].as_str().unwrap_or_default().into(),
                live: false,
                viewers: 0,
            })
        }
        _ => bail!("{} 은(는) 방송 정보를 읽을 수 없습니다.", spec(id)?.name),
    }
}

#[derive(Serialize)]
pub struct Category {
    id: String,
    name: String,
}

fn categories(app: &AppHandle, id: &str, query: &str) -> anyhow::Result<Vec<Category>> {
    let query = query.trim();
    match id {
        "twitch" => {
            if query.is_empty() {
                return Ok(Vec::new());
            }
            let v = api(app, id, "GET", &format!("{TWITCH_API}/search/categories?first=20&query={}", http::enc(query)), None)?;
            Ok(v["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some(Category { id: c["id"].as_str()?.into(), name: c["name"].as_str()?.into() }))
                .collect())
        }
        "youtube" => {
            let v = api(app, id, "GET", &format!("{YOUTUBE_API}/videoCategories?part=snippet&regionCode=KR&hl=ko"), None)?;
            let needle = query.to_lowercase();
            Ok(v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["snippet"]["assignable"].as_bool().unwrap_or(false))
                .filter_map(|c| Some(Category { id: c["id"].as_str()?.into(), name: c["snippet"]["title"].as_str()?.into() }))
                .filter(|c| needle.is_empty() || c.name.to_lowercase().contains(&needle))
                .collect())
        }
        "chzzk" => {
            if query.is_empty() {
                return Ok(Vec::new());
            }
            let v = api(app, id, "GET", &format!("{CHZZK_API}/open/v1/categories/search?size=20&query={}", http::enc(query)), None)?;
            Ok(v["content"]["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    Some(Category {
                        id: format!("{}:{}", c["categoryType"].as_str()?, c["categoryId"].as_str()?),
                        name: c["categoryValue"].as_str()?.into(),
                    })
                })
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

/// 다시 쓸 수 있는 유튜브 스트림(서버 주소, 키, 번호). 없으면 만든다.
fn youtube_stream(app: &AppHandle) -> anyhow::Result<(String, String, String)> {
    const NAME: &str = "HooK Live";
    let read = |s: &Value| -> Option<(String, String, String)> {
        let ing = &s["cdn"]["ingestionInfo"];
        Some((
            ing["ingestionAddress"].as_str()?.to_string(),
            ing["streamName"].as_str()?.to_string(),
            s["id"].as_str()?.to_string(),
        ))
    };
    let list = api(app, "youtube", "GET", &format!("{YOUTUBE_API}/liveStreams?part=snippet,cdn&mine=true&maxResults=50"), None)?;
    if let Some(found) = list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["snippet"]["title"].as_str() == Some(NAME))
        .find_map(read)
    {
        return Ok(found);
    }
    let made = api(
        app,
        "youtube",
        "POST",
        &format!("{YOUTUBE_API}/liveStreams?part=snippet,cdn,contentDetails"),
        Some(&json!({
            "snippet": { "title": NAME },
            "cdn": { "frameRate": "variable", "ingestionType": "rtmp", "resolution": "variable" },
            "contentDetails": { "isReusable": true },
        })),
    )?;
    read(&made).ok_or_else(|| anyhow!("유튜브가 스트림 키를 주지 않았습니다."))
}

/// 유튜브 방송을 만들 때 고르는 것. 값의 이름은 YouTube Live Streaming API 가 쓰는 그대로다.
#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct YoutubeOptions {
    /// 공개 범위: public(공개), unlisted(일부 공개), private(비공개)
    pub privacy: String,
    /// 아동용 방송인지.
    pub made_for_kids: bool,
    /// 지연 시간: normal(보통), low(낮음), ultraLow(매우 낮음)
    pub latency: String,
    /// 유튜브에 예약해 둔 방송의 번호. 있으면 새로 만들지 않고 그 방송에 송출을 잇는다.
    pub broadcast: Option<String>,
}

impl Default for YoutubeOptions {
    fn default() -> Self {
        // 이 고르기가 없던 때와 같다: 공개, 아동용 아님, 지연은 유튜브 기본.
        Self { privacy: "public".into(), made_for_kids: false, latency: "normal".into(), broadcast: None }
    }
}

impl YoutubeOptions {
    fn cleaned(mut self) -> Self {
        if !["public", "unlisted", "private"].contains(&self.privacy.as_str()) {
            self.privacy = "public".into();
        }
        if !["normal", "low", "ultraLow"].contains(&self.latency.as_str()) {
            self.latency = "normal".into();
        }
        self.broadcast = self.broadcast.map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
        self
    }

    fn privacy_name(&self) -> &'static str {
        match self.privacy.as_str() {
            "unlisted" => "일부 공개",
            "private" => "비공개",
            _ => "공개",
        }
    }
}

/// `liveBroadcasts.insert` 에 보낼 몸통. `start` 는 예정 시작 시각(RFC 3339)이다.
fn youtube_broadcast_body(title: &str, start: &str, options: &YoutubeOptions) -> Value {
    json!({
        "snippet": { "title": title, "scheduledStartTime": start },
        "status": { "privacyStatus": options.privacy, "selfDeclaredMadeForKids": options.made_for_kids },
        "contentDetails": {
            "enableAutoStart": true,
            "enableAutoStop": true,
            "latencyPreference": options.latency,
        },
    })
}

/// 유튜브에 예약해 둔(아직 시작하지 않은) 방송.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Upcoming {
    id: String,
    title: String,
    /// 예정 시작 시각(RFC 3339). 정하지 않았으면 비어 있다.
    scheduled: String,
    privacy: String,
    /// 송출이 들어오면 저절로 방송이 켜지는지. 아니면 유튜브 스튜디오에서 시작을 눌러야 한다.
    auto_start: bool,
}

/// `liveBroadcasts.list` 의 응답에서 예약 방송을 읽는다.
fn upcoming_of(list: &Value) -> Vec<Upcoming> {
    list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            Some(Upcoming {
                id: b["id"].as_str()?.to_string(),
                title: b["snippet"]["title"].as_str().unwrap_or_default().to_string(),
                scheduled: b["snippet"]["scheduledStartTime"].as_str().unwrap_or_default().to_string(),
                privacy: b["status"]["privacyStatus"].as_str().unwrap_or_default().to_string(),
                auto_start: b["contentDetails"]["enableAutoStart"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

fn youtube_upcoming(app: &AppHandle) -> anyhow::Result<Vec<Upcoming>> {
    let list = api(
        app,
        "youtube",
        "GET",
        &format!("{YOUTUBE_API}/liveBroadcasts?part=snippet,status,contentDetails&broadcastStatus=upcoming&broadcastType=all&maxResults=50"),
        None,
    )?;
    Ok(upcoming_of(&list))
}

#[derive(Serialize)]
pub struct Applied {
    targets: Vec<TargetView>,
    note: String,
}

fn apply(
    app: &AppHandle,
    id: &str,
    title: &str,
    category: Option<&str>,
    layout: Layout,
    youtube: &YoutubeOptions,
) -> anyhow::Result<Applied> {
    let s = spec(id)?;
    let title = title.trim();
    let category = category.map(str::trim).filter(|c| !c.is_empty());
    let (server, key, note) = match id {
        "twitch" => {
            let c = conf(app, id)?;
            let mut body = serde_json::Map::new();
            if !title.is_empty() {
                body.insert("title".into(), json!(title));
            }
            if let Some(cat) = category {
                body.insert("game_id".into(), json!(cat));
            }
            if !body.is_empty() {
                api(app, id, "PATCH", &format!("{TWITCH_API}/channels?broadcaster_id={}", http::enc(&c.account_id)), Some(&Value::Object(body)))?;
            }
            let v = api(app, id, "GET", &format!("{TWITCH_API}/streams/key?broadcaster_id={}", http::enc(&c.account_id)), None)?;
            let key = v["data"][0]["stream_key"].as_str().ok_or_else(|| anyhow!("트위치가 스트림 키를 주지 않았습니다."))?;
            ("rtmp://live.twitch.tv/app".to_string(), key.to_string(), "트위치 방송 정보를 바꾸고 송출 대상을 넣었습니다.".to_string())
        }
        "youtube" => {
            let (server, key, stream_id) = youtube_stream(app)?;
            // 예약해 둔 방송을 골랐으면 새로 만들지 않고 그 방송에 송출을 잇는다.
            let (bid, title, mut note) = match &youtube.broadcast {
                Some(existing) => {
                    let found = youtube_upcoming(app)?
                        .into_iter()
                        .find(|b| &b.id == existing)
                        .ok_or_else(|| anyhow!("고른 예약 방송을 유튜브에서 찾지 못했습니다. 목록을 다시 불러와 주세요."))?;
                    let note = if found.auto_start {
                        format!("예약해 둔 방송 '{}' 에 송출을 이었습니다. 송출을 시작하면 방송이 켜집니다.", found.title)
                    } else {
                        format!(
                            "예약해 둔 방송 '{}' 에 송출을 이었습니다. 이 방송은 '자동 시작'이 꺼져 있어, 송출을 시작한 뒤 유튜브 스튜디오에서 방송 시작을 눌러야 합니다.",
                            found.title
                        )
                    };
                    // 제목을 비워 두면 예약할 때 정한 제목을 그대로 둔다.
                    (found.id, title.to_string(), note)
                }
                None => {
                    let title = if title.is_empty() { "HooK Live 방송" } else { title };
                    let start = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                    let made = api(
                        app,
                        id,
                        "POST",
                        &format!("{YOUTUBE_API}/liveBroadcasts?part=snippet,status,contentDetails"),
                        Some(&youtube_broadcast_body(title, &start, youtube)),
                    )?;
                    let bid = made["id"].as_str().ok_or_else(|| anyhow!("유튜브가 방송을 만들어 주지 않았습니다."))?.to_string();
                    let note = format!("유튜브에 {} 방송을 만들었습니다. 송출을 시작하면 방송이 켜집니다.", youtube.privacy_name());
                    (bid, title.to_string(), note)
                }
            };
            api(
                app,
                id,
                "POST",
                &format!("{YOUTUBE_API}/liveBroadcasts/bind?part=id,contentDetails&id={}&streamId={}", http::enc(&bid), http::enc(&stream_id)),
                None,
            )?;
            // 카테고리는 영상 정보라 제목과 함께 보내야 한다. 제목을 모르면(예약 방송에 제목을 비워 둠) 건드리지 않는다.
            if let Some(cat) = category.filter(|_| !title.is_empty()) {
                let set = api(
                    app,
                    id,
                    "PUT",
                    &format!("{YOUTUBE_API}/videos?part=snippet"),
                    Some(&json!({ "id": bid, "snippet": { "title": title, "categoryId": cat } })),
                );
                if let Err(e) = set {
                    note.push_str(&format!(" 카테고리는 넣지 못했습니다: {e:#}"));
                }
            }
            update(app, id, |c| c.last_id = bid)?;
            (server, key, note)
        }
        "chzzk" => {
            let mut body = serde_json::Map::new();
            if !title.is_empty() {
                body.insert("defaultLiveTitle".into(), json!(title));
            }
            if let Some((kind, cid)) = category.and_then(|c| c.split_once(':')) {
                body.insert("categoryType".into(), json!(kind));
                body.insert("categoryId".into(), json!(cid));
            }
            if !body.is_empty() {
                api(app, id, "PATCH", &format!("{CHZZK_API}/open/v1/lives/setting"), Some(&Value::Object(body)))?;
            }
            let v = api(app, id, "GET", &format!("{CHZZK_API}/open/v1/streams/key"), None)?;
            let key = v["content"]["streamKey"].as_str().ok_or_else(|| anyhow!("치지직이 스트림 키를 주지 않았습니다."))?;
            (
                "rtmp://global-rtmp.lip2.navercorp.com:8080/relay".to_string(),
                key.to_string(),
                "치지직 방송 설정을 바꾸고 송출 대상을 넣었습니다.".to_string(),
            )
        }
        _ => bail!("{}", s.note),
    };
    let sealed = seal(&key)?;
    let tid = format!("p-{id}");
    let state = app.state::<AppState>();
    let targets = with_settings(&state, |settings| {
        match settings.targets.iter_mut().find(|t| t.id == tid) {
            Some(t) => {
                t.server = server;
                t.key = sealed;
                t.layout = layout;
                t.enabled = true;
            }
            None => settings.targets.push(Target {
                id: tid,
                name: s.name.to_string(),
                server,
                key: sealed,
                layout,
                enabled: true,
                platform: id.to_string(),
            }),
        }
        Ok(target_views(settings))
    })
    .map_err(|e| anyhow!(e))?;
    Ok(Applied { targets, note })
}

/// 주소에 넣을 계정 이름. 글자·숫자·`_`·`-` 만 받는다.
fn slug(text: &str) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .then_some(text)
}

/// 채널 주소를 붙여 넣었으면 그 안에서 채널 이름(유튜브는 영상 번호)만 꺼낸다.
/// 주소가 아니면 그대로 돌려준다.
fn channel_of<'a>(id: &str, input: &'a str) -> &'a str {
    let Some(rest) = input.strip_prefix("https://").or_else(|| input.strip_prefix("http://")) else {
        return input;
    };
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, q.split('#').next().unwrap_or_default()),
        None => (rest.split('#').next().unwrap_or_default(), ""),
    };
    let mut parts = path.split('/').skip(1).filter(|p| !p.is_empty());
    match id {
        "youtube" => query
            .split('&')
            .find_map(|p| p.strip_prefix("v="))
            .or_else(|| parts.last())
            .unwrap_or_default(),
        // twitch.tv/popout/<이름>/chat, chzzk.naver.com/live/<번호>
        "twitch" | "chzzk" => {
            let first = parts.next().unwrap_or_default();
            if matches!(first, "popout" | "live" | "moderator") { parts.next().unwrap_or_default() } else { first }
        }
        _ => parts.next().unwrap_or_default(),
    }
}

fn chat_url(app: &AppHandle, id: &str, channel: Option<&str>) -> anyhow::Result<String> {
    let c = conf(app, id)?;
    let given = channel.map(|s| channel_of(id, s.trim())).filter(|s| !s.is_empty());
    if let Some(bad) = given.filter(|g| slug(g).is_none()) {
        bail!("채널 이름에 쓸 수 없는 글자가 있습니다: {bad}");
    }
    let pick = |own: &str, what: &str| -> anyhow::Result<String> {
        given
            .or_else(|| slug(own))
            .map(str::to_string)
            .ok_or_else(|| anyhow!("{what}"))
    };
    Ok(match id {
        "twitch" => format!("https://www.twitch.tv/popout/{}/chat?popout=", pick(&c.login, "먼저 트위치에 로그인하거나 채널 이름을 넣어 주세요.")?),
        "chzzk" => format!("https://chzzk.naver.com/live/{}/chat", pick(&c.account_id, "먼저 치지직에 로그인하거나 채널 번호를 넣어 주세요.")?),
        "soop" => format!("https://play.sooplive.co.kr/{}?vtype=chat", pick(&c.client_id, "먼저 SOOP 방송국 아이디를 넣어 주세요.")?),
        "youtube" => {
            let video = match given {
                Some(v) => v.to_string(),
                None => match youtube_active(app).ok().flatten() {
                    Some((bid, _)) => bid,
                    None if !c.last_id.is_empty() => c.last_id.clone(),
                    None => bail!("켜져 있는 유튜브 방송이 없습니다. '방송 정보 적용'으로 방송을 먼저 만들어 주세요."),
                },
            };
            format!("https://www.youtube.com/live_chat?is_popout=1&v={}", http::enc(&video))
        }
        _ => bail!("모르는 플랫폼입니다: {id}"),
    })
}

// ── 명령 ──────────────────────────────────────────────────────────────

#[tauri::command]
pub fn platforms(app: AppHandle) -> Reply<Vec<PlatformView>> {
    views(&app)
}

/// 앱 등록값을 넣는다. `secret` 이 비어 있으면 넣어 둔 시크릿을 그대로 둔다.
#[tauri::command]
pub fn platform_config(app: AppHandle, id: String, client: String, secret: Option<String>) -> Reply<Vec<PlatformView>> {
    spec(&id).map_err(text)?;
    let client = client.trim().to_string();
    let secret = secret.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let sealed = secret.as_deref().map(seal).transpose().map_err(text)?;
    update(&app, &id, |c| {
        // 클라이언트 ID 를 비우면 넣어 둔 것을 모두 지운다.
        if client.is_empty() {
            *c = PlatformConf::default();
            return;
        }
        // 다른 앱으로 받은 토큰은 새 등록값과 같이 쓸 수 없다.
        if c.client_id != client || sealed.is_some() {
            forget(c);
        }
        c.client_id = client;
        if let Some(sealed) = sealed {
            c.secret = sealed;
        }
    })
    .map_err(text)?;
    views(&app)
}

#[tauri::command]
pub async fn platform_login(app: AppHandle, id: String) -> Reply<Vec<PlatformView>> {
    blocking(move || {
        login(&app, &id).map_err(text)?;
        views(&app)
    })
    .await
}

#[tauri::command]
pub fn platform_logout(app: AppHandle, id: String) -> Reply<Vec<PlatformView>> {
    spec(&id).map_err(text)?;
    update(&app, &id, forget).map_err(text)?;
    views(&app)
}

#[tauri::command]
pub async fn platform_info(app: AppHandle, id: String) -> Reply<Info> {
    blocking(move || info(&app, &id).map_err(text)).await
}

#[tauri::command]
pub async fn platform_categories(app: AppHandle, id: String, query: String) -> Reply<Vec<Category>> {
    blocking(move || categories(&app, &id, &query).map_err(text)).await
}

#[tauri::command]
pub async fn platform_apply(
    app: AppHandle,
    id: String,
    title: Option<String>,
    category: Option<String>,
    layout: Option<Layout>,
    youtube: Option<YoutubeOptions>,
) -> Reply<Applied> {
    blocking(move || {
        let youtube = youtube.unwrap_or_default().cleaned();
        apply(&app, &id, title.as_deref().unwrap_or_default(), category.as_deref(), layout.unwrap_or(Layout::Main), &youtube)
            .map_err(text)
    })
    .await
}

/// 유튜브에 예약해 둔 방송 목록. 방송을 새로 만드는 대신 이 가운데 하나를 고를 수 있다.
#[tauri::command]
pub async fn youtube_broadcasts(app: AppHandle) -> Reply<Vec<Upcoming>> {
    blocking(move || youtube_upcoming(&app).map_err(text)).await
}

/// 플랫폼의 채팅 창을 따로 띄운다. 이 창의 페이지는 프로그램 명령을 부를 수 없다
/// (권한을 `main` 창의 내장 화면에만 주었다).
#[tauri::command]
pub async fn platform_chat(app: AppHandle, id: String, channel: Option<String>) -> Reply<()> {
    let name = spec(&id).map_err(text)?.name;
    let url = {
        let (app, id) = (app.clone(), id.clone());
        blocking(move || chat_url(&app, &id, channel.as_deref()).map_err(text)).await?
    };
    let label = format!("chat-{id}");
    if let Some(open) = app.get_webview_window(&label) {
        let _ = open.close();
    }
    let url = url.parse().map_err(|_| "채팅 주소를 만들지 못했습니다.".to_string())?;
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url))
        .title(format!("{name} 채팅 · HooK Live"))
        .inner_size(380.0, 640.0)
        .min_inner_size(280.0, 320.0)
        .build()
        .map_err(|e| format!("채팅 창을 열지 못했습니다: {e}"))?;
    Ok(())
}

/// 연결된 플랫폼의 지금 시청자 수. 읽지 못한 곳은 빠진다.
#[tauri::command]
pub async fn platform_viewers(app: AppHandle) -> Reply<HashMap<String, u64>> {
    blocking(move || {
        let mut out = HashMap::new();
        for s in SPECS.iter().filter(|s| s.features.viewers) {
            let on = conf(&app, s.id).map(|c| connected(s.id, &c)).unwrap_or(false);
            if !on {
                continue;
            }
            if let Ok(i) = info(&app, s.id) {
                if i.live {
                    out.insert(s.id.to_string(), i.viewers);
                }
            }
        }
        Ok(out)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_options_default_to_old_behaviour() {
        // 화면이 이 값을 보내지 않던 때와 같아야 한다: 공개, 아동용 아님, 새 방송.
        let old: YoutubeOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(old, YoutubeOptions::default());
        assert_eq!((old.privacy.as_str(), old.made_for_kids, old.latency.as_str(), &old.broadcast), ("public", false, "normal", &None));

        let odd: YoutubeOptions =
            serde_json::from_str(r#"{"privacy":"friends","latency":"fastest","made_for_kids":true,"broadcast":"  "}"#).unwrap();
        let odd = odd.cleaned();
        assert_eq!((odd.privacy.as_str(), odd.latency.as_str(), odd.made_for_kids, odd.broadcast), ("public", "normal", true, None));
    }

    #[test]
    fn youtube_broadcast_body_follows_the_api() {
        let options = YoutubeOptions { privacy: "unlisted".into(), made_for_kids: true, latency: "ultraLow".into(), broadcast: None };
        let body = youtube_broadcast_body("제목", "2026-01-02T03:04:05Z", &options);
        assert_eq!(body["snippet"]["title"], "제목");
        assert_eq!(body["snippet"]["scheduledStartTime"], "2026-01-02T03:04:05Z");
        assert_eq!(body["status"]["privacyStatus"], "unlisted");
        assert_eq!(body["status"]["selfDeclaredMadeForKids"], true);
        assert_eq!(body["contentDetails"]["latencyPreference"], "ultraLow");
        assert_eq!(body["contentDetails"]["enableAutoStart"], true);
        assert_eq!(body["contentDetails"]["enableAutoStop"], true);
        assert_eq!(options.privacy_name(), "일부 공개");
    }

    #[test]
    fn upcoming_broadcasts_are_read_from_the_list() {
        let list = json!({ "items": [
            { "id": "a1", "snippet": { "title": "토요일 방송", "scheduledStartTime": "2026-02-03T10:00:00Z" },
              "status": { "privacyStatus": "private" }, "contentDetails": { "enableAutoStart": true } },
            { "id": "b2", "snippet": {}, "status": {}, "contentDetails": {} },
            { "snippet": { "title": "번호 없음" } },
        ] });
        let got = upcoming_of(&list);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], Upcoming {
            id: "a1".into(), title: "토요일 방송".into(), scheduled: "2026-02-03T10:00:00Z".into(), privacy: "private".into(), auto_start: true,
        });
        assert_eq!((got[1].id.as_str(), got[1].title.as_str(), got[1].auto_start), ("b2", "", false));
        assert!(upcoming_of(&json!({})).is_empty());
    }

    #[test]
    fn slug_rejects_path_tricks() {
        assert_eq!(slug(" abc_1-2 "), Some("abc_1-2"));
        assert_eq!(slug("a/b"), None);
        assert_eq!(slug("a?b=1"), None);
        assert_eq!(slug(""), None);
    }

    #[test]
    fn takes_the_channel_out_of_an_address() {
        assert_eq!(channel_of("twitch", "somebody"), "somebody");
        assert_eq!(channel_of("twitch", "https://www.twitch.tv/somebody"), "somebody");
        assert_eq!(channel_of("twitch", "https://www.twitch.tv/popout/somebody/chat?popout="), "somebody");
        assert_eq!(channel_of("chzzk", "https://chzzk.naver.com/live/0123abcd"), "0123abcd");
        assert_eq!(channel_of("chzzk", "https://chzzk.naver.com/0123abcd"), "0123abcd");
        assert_eq!(channel_of("youtube", "https://www.youtube.com/watch?v=abc_DEF-123&t=5"), "abc_DEF-123");
        assert_eq!(channel_of("youtube", "https://youtu.be/abc_DEF-123"), "abc_DEF-123");
        assert_eq!(channel_of("soop", "https://play.sooplive.co.kr/bjid/12345"), "bjid");
        assert_eq!(channel_of("twitch", "https://www.twitch.tv/"), "");
    }

    #[test]
    fn reads_server_reasons() {
        assert_eq!(reason(&json!({ "message": "authorization_pending" })), "authorization_pending");
        assert_eq!(reason(&json!({ "error": { "message": "quota" } })), "quota");
        assert_eq!(reason(&json!({ "error": "invalid_grant" })), "invalid_grant");
    }
}
