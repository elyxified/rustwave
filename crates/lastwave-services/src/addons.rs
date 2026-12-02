use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

use lastwave_core::ResolvedStream;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddonQuota {
    pub used: u32,
    pub limit: u32,
}

#[derive(Clone)]
pub struct AddonClient {
    http: Client,
    pub roots: Vec<String>,
    secret: String,
}

impl AddonClient {
    pub fn new(roots: Vec<String>, secret: impl Into<String>) -> Self {
        Self {
            http: lastwave_core::shared_http_client().clone(),
            roots,
            secret: secret.into(),
        }
    }

    pub fn sign_request(&self, method: &str, path: &str, token: &str, ts: i64) -> String {
        let payload = format!("{ts}\n{method}\n{path}\n{token}");
        let mut mac =
            HmacSha256::new_from_slice(self.secret.as_bytes()).expect("HMAC accepts any key size");
        mac.update(payload.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    pub async fn resolve_lossless(
        &self,
        title: &str,
        artist: &str,
        quality_code: i32,
    ) -> Result<Option<ResolvedStream>> {
        let Some(root) = self.roots.first() else {
            return Ok(None);
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let path = "/stream";
        let sig = self.sign_request("GET", path, "", ts);
        let url = format!("{}{}", root.trim_end_matches('/'), path);

        let resp = self
            .http
            .get(&url)
            .query(&[
                ("title", title),
                ("artist", artist),
                ("quality", &quality_code.to_string()),
            ])
            .header("X-LW-TS", ts.to_string())
            .header("X-LW-Sign", sig)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        let json: Value = resp.json().await?;
        let Some(stream_url) = json.get("url").and_then(Value::as_str) else {
            return Ok(None);
        };
        if stream_url.is_empty() {
            return Ok(None);
        }
        Ok(Some(ResolvedStream {
            url: stream_url.to_string(),
            mime_type: json
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("audio/flac")
                .to_string(),
            bitrate_kbps: json
                .get("bitrateKbps")
                .and_then(Value::as_u64)
                .unwrap_or(1411) as u32,
            audio_codec: json
                .get("codec")
                .and_then(Value::as_str)
                .unwrap_or("FLAC")
                .to_string(),
            cache_key: format!("addon:{title}|{artist}:{quality_code}"),
            request_headers: Default::default(),
            is_lossless: true,
            bit_depth: json.get("bitDepth").and_then(Value::as_u64).unwrap_or(24) as u16,
            sampling_rate_khz: json
                .get("sampleRateKhz")
                .and_then(Value::as_f64)
                .unwrap_or(96.0) as f32,
            artwork_url: String::new(),
            album_title: String::new(),
            expires_at_ms: None,
            watchtime_url: String::new(),
        }))
    }
}
