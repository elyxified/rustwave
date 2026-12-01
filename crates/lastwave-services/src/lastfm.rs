use std::collections::BTreeMap;

use anyhow::Result;
use md5::{Digest, Md5};
use reqwest::Client;
use serde_json::Value;

const LASTFM_BASE_URL: &str = "https://ws.audioscrobbler.com/2.0/";

#[derive(Clone)]
pub struct LastFmClient {
    http: Client,
    api_key: String,
    api_secret: String,
}

impl LastFmClient {
    pub fn new(api_key: impl Into<String>, api_secret: impl Into<String>) -> Self {
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            api_key: api_key.into(),
            api_secret: api_secret.into(),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.api_key.is_empty() && !self.api_secret.is_empty()
    }

    pub fn sign_params(&self, params: &BTreeMap<String, String>) -> String {
        let mut sig_base = String::new();
        for (k, v) in params {
            if k == "format" || k == "callback" {
                continue;
            }
            sig_base.push_str(k);
            sig_base.push_str(v);
        }
        sig_base.push_str(&self.api_secret);
        let digest = Md5::digest(sig_base.as_bytes());
        hex::encode(digest)
    }

    pub async fn get_auth_token(&self) -> Result<String> {
        let mut params = BTreeMap::new();
        params.insert("method".into(), "auth.getToken".into());
        params.insert("api_key".into(), self.api_key.clone());
        let sig = self.sign_params(&params);
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let resp: Value = self.http.get(LASTFM_BASE_URL).query(&params).send().await?.json().await?;
        Ok(resp
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    pub fn auth_web_url(&self, token: &str) -> String {
        format!(
            "https://www.last.fm/api/auth/?api_key={}&token={}",
            self.api_key, token
        )
    }

    pub async fn get_session(&self, token: &str) -> Result<(String, String)> {
        let mut params = BTreeMap::new();
        params.insert("method".into(), "auth.getSession".into());
        params.insert("api_key".into(), self.api_key.clone());
        params.insert("token".into(), token.to_string());
        let sig = self.sign_params(&params);
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let resp: Value = self.http.get(LASTFM_BASE_URL).query(&params).send().await?.json().await?;
        let sk = resp
            .pointer("/session/key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let name = resp
            .pointer("/session/name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Ok((sk, name))
    }

    pub async fn update_now_playing(
        &self,
        session_key: &str,
        artist: &str,
        track: &str,
        album: &str,
        duration_sec: u64,
    ) -> Result<()> {
        if !self.is_configured() || session_key.is_empty() {
            return Ok(());
        }
        let mut params = BTreeMap::new();
        params.insert("method".into(), "track.updateNowPlaying".into());
        params.insert("api_key".into(), self.api_key.clone());
        params.insert("sk".into(), session_key.to_string());
        params.insert("artist".into(), artist.to_string());
        params.insert("track".into(), track.to_string());
        if !album.is_empty() {
            params.insert("album".into(), album.to_string());
        }
        if duration_sec > 0 {
            params.insert("duration".into(), duration_sec.to_string());
        }
        let sig = self.sign_params(&params);
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let _ = self.http.post(LASTFM_BASE_URL).form(&params).send().await?;
        Ok(())
    }

    pub async fn scrobble(
        &self,
        session_key: &str,
        artist: &str,
        track: &str,
        album: &str,
        timestamp_sec: i64,
    ) -> Result<()> {
        if !self.is_configured() || session_key.is_empty() {
            return Ok(());
        }
        let mut params = BTreeMap::new();
        params.insert("method".into(), "track.scrobble".into());
        params.insert("api_key".into(), self.api_key.clone());
        params.insert("sk".into(), session_key.to_string());
        params.insert("artist".into(), artist.to_string());
        params.insert("track".into(), track.to_string());
        params.insert("timestamp".into(), timestamp_sec.to_string());
        if !album.is_empty() {
            params.insert("album".into(), album.to_string());
        }
        let sig = self.sign_params(&params);
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let _ = self.http.post(LASTFM_BASE_URL).form(&params).send().await?;
        Ok(())
    }
}
