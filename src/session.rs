/*
 * Copyright 2026 young1lin
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! The admin session (SPEC §host.session): who may use `/api/*` and the panel.
//!
//! The loopback checks keep other machines and rebinding pages out; they cannot tell one local
//! process from another, so until this module any process on the machine could read every
//! connection and run remote commands with one `curl`. Two credentials now open the admin
//! surface, on top of those checks, never instead of them:
//!
//! - a **browser session**: a cookie `swiss_session_<port>` signed with HMAC-SHA256 under a
//!   signing key that survives restarts, so a signed-in browser stays signed in. A browser gets
//!   one only by redeeming a **login token** on `GET /?token=` - single-use and good for
//!   [`TICKET_TTL_MS`], minted for `swiss start` / `swiss open` (SPEC §host.session: a per-process
//!   startup token, tightened to one use);
//! - the **CLI key**, sent as `X-Swiss-Key`: rotated on every daemon start and readable only by
//!   unsealing `session.json`, i.e. by the same OS user on the same machine.
//!
//! Both secrets live in `SWISS_HOME/session.json`, sealed like every other state file.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::http::{header, HeaderMap, Method};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use swiss_core::util::{now_ms, random_hex};

/// The header the CLI sends its key in. Not `Authorization`: that one carries MCP bearer
/// tokens, and the two credentials must never be mistaken for each other.
pub const CLI_KEY_HEADER: &str = "x-swiss-key";
/// The state file both secrets live in, under SWISS_HOME.
pub const SESSION_FILE: &str = "session.json";
/// A login token is good for this long after it is minted, and for one use.
pub const TICKET_TTL_MS: u64 = 120_000;
/// A browser session lasts this long; signing in again starts a new one.
pub const SESSION_TTL_MS: u64 = 30 * 24 * 3600 * 1000;
/// Unredeemed login tokens kept at most - a loop minting them cannot grow the map.
const MAX_TICKETS: usize = 16;
/// Clock skew tolerated on a cookie's issue time.
const SKEW_MS: u64 = 5 * 60 * 1000;

type HmacSha256 = Hmac<Sha256>;

pub struct AdminSession {
    port: u16,
    signing: Vec<u8>,
    cli_key: String,
    /// Unredeemed login tokens with their expiry, oldest first: every token lives the same
    /// TTL, so insertion order is expiry order.
    tickets: Mutex<VecDeque<(String, u64)>>,
}

/// The session cookie's name on a port: one per port, because a browser sends every cookie of
/// 127.0.0.1 to every port of it.
pub fn cookie_name_for(port: u16) -> String {
    format!("swiss_session_{port}")
}

/// What `session.json` holds after a daemon start: the signing key carried over (or made the
/// first time), and a fresh CLI key. Pure, so the rotation rule is tested without a master key.
pub fn next_state(existing: Option<&Value>) -> Value {
    let signing = existing
        .and_then(|v| v.get("signingKey"))
        .and_then(Value::as_str)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string)
        .unwrap_or_else(|| random_hex(32));
    json!({ "signingKey": signing, "cliKey": random_hex(32) })
}

/// The CLI key the running daemon accepts, read from the sealed `session.json`. None when the
/// gateway never started under this home, or the file cannot be unsealed.
pub fn read_cli_key(path: &Path) -> Option<String> {
    let state = swiss_core::secure::statefile::read_secure_json(path).ok()??;
    state
        .get("cliKey")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl AdminSession {
    /// The daemon's boot step: keep the signing key, rotate the CLI key, seal the file back.
    pub fn load_or_create(path: &Path, port: u16) -> Result<Arc<Self>, String> {
        let existing = swiss_core::secure::statefile::read_secure_json(path)
            .map_err(|e| format!("session: {e}"))?;
        let state = next_state(existing.as_ref());
        swiss_core::secure::statefile::write_secure_json(path, &state)
            .map_err(|e| format!("session: {e}"))?;
        Self::from_state(&state, port)
    }

    /// A session over a given state (`next_state`'s shape) - what tests build directly.
    pub fn from_state(state: &Value, port: u16) -> Result<Arc<Self>, String> {
        let signing = state
            .get("signingKey")
            .and_then(Value::as_str)
            .and_then(decode_hex)
            .filter(|k| k.len() == 32)
            .ok_or("session: signingKey is not 32 bytes of hex")?;
        let cli_key = state
            .get("cliKey")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("session: cliKey is missing")?
            .to_string();
        Ok(Arc::new(AdminSession {
            port,
            signing,
            cli_key,
            tickets: Mutex::new(VecDeque::new()),
        }))
    }

    pub fn cookie_name(&self) -> String {
        cookie_name_for(self.port)
    }

    /// A fresh single-use login token.
    pub fn mint_ticket(&self) -> String {
        self.mint_ticket_at(now_ms())
    }

    fn mint_ticket_at(&self, now: u64) -> String {
        let token = random_hex(32);
        let mut tickets = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        tickets.retain(|(_, expires)| *expires > now);
        while tickets.len() >= MAX_TICKETS {
            // The oldest goes: the newest request is the one a person is waiting on.
            tickets.pop_front();
        }
        tickets.push_back((token.clone(), now + TICKET_TTL_MS));
        token
    }

    /// Spend a login token: true once, for a token minted here and not yet expired.
    pub fn redeem_ticket(&self, token: &str) -> bool {
        self.redeem_ticket_at(token, now_ms())
    }

    fn redeem_ticket_at(&self, token: &str, now: u64) -> bool {
        let mut tickets = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        tickets.retain(|(_, expires)| *expires > now);
        match tickets.iter().position(|(t, _)| constant_time_eq(t.as_bytes(), token.as_bytes())) {
            Some(at) => tickets.remove(at).is_some(),
            None => false,
        }
    }

    /// The `Set-Cookie` value that signs a browser in for [`SESSION_TTL_MS`].
    pub fn issue_cookie(&self) -> String {
        self.issue_cookie_at(now_ms())
    }

    /// The same sign-in for the gateway this home is moving to (SPEC §host.port): the signing
    /// key is the home's and survives the restart, so the gateway on `port` takes the cookie
    /// as its own and the browser that asked for the move follows it signed in.
    pub fn issue_cookie_for(&self, port: u16) -> String {
        self.issue_cookie_for_at(port, now_ms())
    }

    fn issue_cookie_at(&self, issued: u64) -> String {
        self.issue_cookie_for_at(self.port, issued)
    }

    fn issue_cookie_for_at(&self, port: u16, issued: u64) -> String {
        let nonce = random_hex(16);
        let mac = self.mac_for(port, issued, &nonce);
        format!(
            "{}=v1.{issued}.{nonce}.{mac}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
            cookie_name_for(port),
            SESSION_TTL_MS / 1000
        )
    }

    /// Whether the request carries this gateway's CLI key or a valid session cookie.
    pub fn authorized(&self, headers: &HeaderMap) -> bool {
        self.cli_key_ok(headers) || self.cookie_ok(headers)
    }

    pub fn cli_key_ok(&self, headers: &HeaderMap) -> bool {
        headers
            .get(CLI_KEY_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|k| constant_time_eq(k.as_bytes(), self.cli_key.as_bytes()))
    }

    pub fn cookie_ok(&self, headers: &HeaderMap) -> bool {
        let name = self.cookie_name();
        headers
            .get_all(axum::http::header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .filter(|(k, _)| *k == name)
            .any(|(_, value)| self.cookie_value_ok(value))
    }

    fn cookie_value_ok(&self, value: &str) -> bool {
        self.cookie_value_ok_at(value, now_ms())
    }

    fn cookie_value_ok_at(&self, value: &str, now: u64) -> bool {
        let mut parts = value.split('.');
        let (Some("v1"), Some(issued), Some(nonce), Some(mac), None) =
            (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let Ok(issued) = issued.parse::<u64>() else {
            return false;
        };
        if issued > now.saturating_add(SKEW_MS) || now.saturating_sub(issued) >= SESSION_TTL_MS {
            return false;
        }
        constant_time_eq(self.mac_for(self.port, issued, nonce).as_bytes(), mac.as_bytes())
    }

    /// The cookie's signature: the port is inside it, so a cookie minted for one instance is
    /// never accepted by another that happens to share a signing key (a copied test home).
    fn mac_for(&self, port: u16, issued: u64, nonce: &str) -> String {
        let mut mac =
            HmacSha256::new_from_slice(&self.signing).expect("HMAC takes a key of any length");
        mac.update(format!("swiss-session|v1|{port}|{issued}|{nonce}").as_bytes());
        mac.finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Why a request the session COOKIE vouches for must still be refused, or None when it may pass
/// (SPEC §host.session). The cookie says "a browser that signed in", not which page in it asks:
/// `SameSite=Strict` counts every port of 127.0.0.1 as one site and a cookie carries no port, so
/// a page on another local port (a dev server, a hostile package's demo page) gets it attached
/// to a blind `text/plain` POST - no preflight, and running a job needs no answer. The browser's
/// own provenance headers decide, read the way Go's `http.CrossOriginProtection` reads them:
/// `Sec-Fetch-Site` when the browser sends it, else `Origin` against `Host` - a same-origin
/// page's `Origin` names its own `Host`, port included, whatever port an SSH forward put it on.
/// A write carrying neither is refused: only a browser holds the cookie, and every current
/// browser sends `Origin` on a write. The CLI key never comes here - no page can send it.
pub fn cross_origin_reason(method: &Method, headers: &HeaderMap) -> Option<String> {
    if let Some(site) = header_text(headers, "sec-fetch-site") {
        return match site {
            "same-origin" | "none" => None,
            other => Some(format!("a {other} page cannot use this browser's sign-in")),
        };
    }
    let host = header_text(headers, header::HOST).unwrap_or("");
    match header_text(headers, header::ORIGIN) {
        Some(origin) if origin_names_host(origin, host) => None,
        Some(origin) => Some(format!("Origin \"{origin}\" is not this panel")),
        None if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) => None,
        None => Some("a signed-in browser's write must carry Origin".into()),
    }
}

/// `Origin`'s authority equals `Host`, port included, the host compared case-insensitively
/// (SPEC §host.session, SPEC §bus.security). Shared so the bus upgrade does not keep a
/// second copy of the comparison.
fn origin_names_host(origin: &str, host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .is_some_and(|authority| authority.eq_ignore_ascii_case(host))
}

/// Why `GET /api/bus` must still be refused after the session gate, or None when the
/// upgrade may proceed (SPEC §bus.security). A WebSocket handshake is not covered by
/// `SameSite` or CORS, so the request must carry an `Origin` that names this `Host`.
/// A missing Origin is the one exception, and only when the CLI key is what the gate
/// accepted: no browser can send that key. A foreign Origin is refused even then.
pub fn bus_origin_reason(headers: &HeaderMap, cli_key_accepted: bool) -> Option<String> {
    let host = header_text(headers, header::HOST).unwrap_or("");
    match header_text(headers, header::ORIGIN) {
        Some(origin) if origin_names_host(origin, host) => None,
        Some(origin) => Some(format!("Origin \"{origin}\" is not this panel")),
        None if cli_key_accepted => None,
        None => Some("the event bus upgrade must carry Origin".into()),
    }
}

fn header_text(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Equal-length inputs compared without an early exit, so a guess's timing says nothing about
/// how many leading bytes were right.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn session(port: u16) -> Arc<AdminSession> {
        AdminSession::from_state(&next_state(None), port).expect("a session")
    }

    fn with_cookie(set_cookie: &str) -> HeaderMap {
        let pair = set_cookie.split(';').next().expect("name=value");
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::COOKIE, HeaderValue::from_str(&format!("theme=dark; {pair}")).unwrap());
        h
    }

    fn provenance(method: Method, pairs: &[(&'static str, &str)]) -> Option<String> {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:19999"));
        for (name, value) in pairs {
            h.insert(*name, HeaderValue::from_str(value).unwrap());
        }
        cross_origin_reason(&method, &h)
    }

    #[test]
    fn a_cookie_for_the_next_port_signs_in_there_and_nowhere_else() {
        let state = next_state(None);
        let here = AdminSession::from_state(&state, 19998).expect("a session");
        let there = AdminSession::from_state(&state, 20431).expect("the same home on the new port");
        let moved = here.issue_cookie_for(20431);
        assert!(moved.starts_with("swiss_session_20431=v1."), "named for the new port");
        assert!(there.cookie_ok(&with_cookie(&moved)), "the gateway on the new port takes it");
        assert!(!here.cookie_ok(&with_cookie(&moved)), "the old port does not");
        let renamed = moved.replacen("swiss_session_20431", "swiss_session_19998", 1);
        assert!(!here.cookie_ok(&with_cookie(&renamed)), "the port is inside the signature");
        let stranger = AdminSession::from_state(&next_state(None), 20431).expect("another home");
        assert!(!stranger.cookie_ok(&with_cookie(&moved)), "another home's key does not take it");
    }

    #[test]
    fn a_cookie_counts_only_from_the_panels_own_pages() {
        // The browser's own word first.
        assert_eq!(provenance(Method::POST, &[("sec-fetch-site", "same-origin")]), None);
        assert_eq!(provenance(Method::GET, &[("sec-fetch-site", "none")]), None);
        let same_site = [("sec-fetch-site", "same-site"), ("origin", "http://127.0.0.1:19999")];
        assert!(provenance(Method::POST, &same_site).is_some(), "Sec-Fetch-Site outranks Origin");
        assert!(provenance(Method::GET, &[("sec-fetch-site", "cross-site")]).is_some());
        // Without it, Origin against Host, port included.
        assert_eq!(provenance(Method::POST, &[("origin", "http://127.0.0.1:19999")]), None);
        for origin in [
            "http://127.0.0.1:5173",
            "http://127.0.0.1",
            "http://localhost:19999",
            "http://127.0.0.1:19999.evil.test",
            "http://127.0.0.1:19999@evil.test",
            "null",
        ] {
            assert!(provenance(Method::POST, &[("origin", origin)]).is_some(), "{origin}");
        }
        // Neither: a read passes (no page can see the answer), a write does not.
        assert_eq!(provenance(Method::GET, &[]), None);
        assert!(provenance(Method::POST, &[]).is_some());
        assert!(provenance(Method::DELETE, &[]).is_some());
    }

    #[test]
    fn the_bus_upgrade_requires_an_origin_that_names_this_host() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:19999"));
        assert!(bus_origin_reason(&headers, false).is_some(), "a missing Origin is refused");
        assert!(bus_origin_reason(&headers, true).is_none(), "the CLI key is the one exception");

        headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:19999"));
        assert!(bus_origin_reason(&headers, false).is_none());
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:19999"));
        headers.insert(header::HOST, HeaderValue::from_static("Localhost:19999"));
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost:19999"));
        assert!(bus_origin_reason(&headers, false).is_none(), "the host is compared case-insensitively");

        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:19999"));
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:5173"));
        assert!(bus_origin_reason(&headers, true).is_some(), "the key does not excuse a foreign Origin");
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:19999.evil.test"));
        assert!(bus_origin_reason(&headers, true).is_some());
    }

    #[test]
    fn a_restart_keeps_the_signing_key_and_rotates_the_cli_key() {
        let first = next_state(None);
        let second = next_state(Some(&first));
        assert_eq!(first["signingKey"], second["signingKey"]);
        assert_ne!(first["cliKey"], second["cliKey"]);
        // A damaged signing key is replaced, not trusted.
        let broken = json!({ "signingKey": "zz", "cliKey": "x" });
        assert_eq!(next_state(Some(&broken))["signingKey"].as_str().unwrap().len(), 64);
    }

    #[test]
    fn a_login_token_works_once_and_only_if_minted_here() {
        let s = session(19999);
        let t = s.mint_ticket();
        assert!(!s.redeem_ticket("not-a-ticket"));
        assert!(s.redeem_ticket(&t));
        assert!(!s.redeem_ticket(&t), "single use");
        assert!(!session(19999).redeem_ticket(&s.mint_ticket()), "another process's token");
    }

    #[test]
    fn unredeemed_tokens_are_bounded() {
        let s = session(19999);
        let first = s.mint_ticket();
        for _ in 0..MAX_TICKETS {
            s.mint_ticket();
        }
        assert!(s.tickets.lock().unwrap().len() <= MAX_TICKETS);
        assert!(!s.redeem_ticket(&first), "the oldest made room");
    }

    #[test]
    fn tickets_and_signed_cookies_expire_at_their_ttl_without_sleeping() {
        let s = session(19999);
        let now = 1_000_000;
        let live = s.mint_ticket_at(now);
        assert!(s.redeem_ticket_at(&live, now + TICKET_TTL_MS - 1));
        let expired = s.mint_ticket_at(now);
        assert!(!s.redeem_ticket_at(&expired, now + TICKET_TTL_MS));
        let cookie = s.issue_cookie_at(now);
        let value = cookie.split(';').next().unwrap().split_once('=').unwrap().1;
        assert!(s.cookie_value_ok_at(value, now + SESSION_TTL_MS - 1));
        assert!(!s.cookie_value_ok_at(value, now + SESSION_TTL_MS));
        assert!(!s.cookie_value_ok_at(value, now - SKEW_MS - 1));
    }

    #[test]
    fn a_session_cookie_opens_the_gate_and_a_forged_one_does_not() {
        let s = session(19999);
        let cookie = s.issue_cookie();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        assert!(s.authorized(&with_cookie(&cookie)));
        // Another key, the same shape: refused.
        assert!(!session(19999).authorized(&with_cookie(&cookie)));
        // The same key on another port: refused (the port is signed in).
        let state = json!({ "signingKey": "ab".repeat(32), "cliKey": "k" });
        let a = AdminSession::from_state(&state, 19999).unwrap();
        let b = AdminSession::from_state(&state, 19998).unwrap();
        let on_a = a.issue_cookie().replace("swiss_session_19999", "swiss_session_19998");
        assert!(!b.authorized(&with_cookie(&on_a)));
        // A tampered issue time breaks the signature.
        let pair = cookie.split(';').next().unwrap();
        let (name, value) = pair.split_once('=').unwrap();
        let mut parts: Vec<&str> = value.split('.').collect();
        let bumped = (parts[1].parse::<u64>().unwrap() + 1).to_string();
        parts[1] = &bumped;
        assert!(!s.authorized(&with_cookie(&format!("{name}={}", parts.join(".")))));
        assert!(!s.authorized(&HeaderMap::new()));
    }

    #[test]
    fn the_cli_key_opens_the_gate_only_when_exact() {
        let state = next_state(None);
        let s = AdminSession::from_state(&state, 19999).unwrap();
        let key = state["cliKey"].as_str().unwrap();
        let mut h = HeaderMap::new();
        h.insert(CLI_KEY_HEADER, HeaderValue::from_str(key).unwrap());
        assert!(s.authorized(&h));
        h.insert(CLI_KEY_HEADER, HeaderValue::from_str(&key[..key.len() - 1]).unwrap());
        assert!(!s.authorized(&h));
        // The MCP bearer slot is not the CLI key's.
        let mut bearer = HeaderMap::new();
        bearer.insert(axum::http::header::AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {key}")).unwrap());
        assert!(!s.authorized(&bearer));
    }
}
