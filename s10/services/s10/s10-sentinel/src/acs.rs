//! Azure Communication Services SMS client.
//!
//! This calls the ACS REST API directly (`POST /sms?api-version=2021-03-07`),
//! signing each request with HMAC-SHA256 and the resource's access key. That
//! saves pulling in an Azure SDK for a single call. The connection string
//! comes from a Key Vault reference and has the form
//! `endpoint=https://<name>.communication.azure.com/;accesskey=<base64>`.
//!
//! Signing follows the ACS HMAC scheme:
//!   string-to-sign = "POST\n<path?query>\n<x-ms-date>;<host>;<content-sha256>"
//!   Authorization  = "HMAC-SHA256 SignedHeaders=x-ms-date;host;x-ms-content-sha256&Signature=<b64>"

use anyhow::{bail, Context};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

const SMS_PATH_AND_QUERY: &str = "/sms?api-version=2021-03-07";

/// A parsed ACS connection string. `Debug` is written by hand so the access
/// key can never end up in a log line.
#[derive(Clone, PartialEq, Eq)]
pub struct AcsCredentials {
    /// `https://<name>.communication.azure.com` with no trailing slash.
    pub endpoint: String,
    /// The access key, already base64-decoded.
    key: Vec<u8>,
}

impl std::fmt::Debug for AcsCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcsCredentials")
            .field("endpoint", &self.endpoint)
            .field("key", &"<redacted>")
            .finish()
    }
}

impl AcsCredentials {
    pub fn parse(conn: &str) -> anyhow::Result<Self> {
        let mut endpoint = None;
        let mut key = None;
        for part in conn.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            match k.trim().to_ascii_lowercase().as_str() {
                "endpoint" => endpoint = Some(v.trim().trim_end_matches('/').to_string()),
                // The key is base64 and may end in '=', so take everything after
                // the first '='. split_once already does that.
                "accesskey" => key = Some(v.trim().to_string()),
                _ => {}
            }
        }
        let endpoint = endpoint.context("ACS connection string has no endpoint=")?;
        if !endpoint.starts_with("https://") {
            bail!("ACS endpoint must be https");
        }
        let key = B64
            .decode(key.context("ACS connection string has no accesskey=")?)
            .context("ACS accesskey is not valid base64")?;
        Ok(Self { endpoint, key })
    }

    fn host(&self) -> anyhow::Result<String> {
        let url = reqwest::Url::parse(&self.endpoint).context("ACS endpoint is not a URL")?;
        let host = url.host_str().context("ACS endpoint has no host")?;
        Ok(match url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        })
    }
}

/// Headers for one signed request.
#[derive(Debug, PartialEq, Eq)]
pub struct SignedHeaders {
    pub date: String,
    pub content_sha256: String,
    pub authorization: String,
}

/// Sign a POST. `date` is an RFC 1123 GMT timestamp. It's passed in so the
/// signature is deterministic under test.
pub fn sign(
    creds: &AcsCredentials,
    path_and_query: &str,
    body: &[u8],
    date: &str,
) -> anyhow::Result<SignedHeaders> {
    let content_sha256 = B64.encode(Sha256::digest(body));
    let host = creds.host()?;
    let to_sign = format!("POST\n{path_and_query}\n{date};{host};{content_sha256}");
    let mut mac = Hmac::<Sha256>::new_from_slice(&creds.key).context("hmac key")?;
    mac.update(to_sign.as_bytes());
    let signature = B64.encode(mac.finalize().into_bytes());
    Ok(SignedHeaders {
        date: date.to_string(),
        content_sha256,
        authorization: format!(
            "HMAC-SHA256 SignedHeaders=x-ms-date;host;x-ms-content-sha256&Signature={signature}"
        ),
    })
}

pub fn sms_body(from: &str, to: &[String], message: &str) -> serde_json::Value {
    serde_json::json!({
        "from": from,
        "smsRecipients": to.iter().map(|t| serde_json::json!({ "to": t })).collect::<Vec<_>>(),
        "message": message,
        "smsSendOptions": { "enableDeliveryReport": false },
    })
}

/// How many recipients ACS accepted, from the 202 response body.
pub fn accepted_count(resp: &serde_json::Value) -> usize {
    resp.get("value")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter(|i| i.get("successful").and_then(|s| s.as_bool()) == Some(true))
                .count()
        })
        .unwrap_or(0)
}

/// Send one SMS to every recipient. Returns how many ACS accepted. An error
/// means the request itself failed (network, auth, 4xx/5xx).
pub async fn send_sms(
    client: &reqwest::Client,
    creds: &AcsCredentials,
    from: &str,
    to: &[String],
    message: &str,
) -> anyhow::Result<usize> {
    let body = serde_json::to_vec(&sms_body(from, to, message))?;
    let date = chrono::Utc::now()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let h = sign(creds, SMS_PATH_AND_QUERY, &body, &date)?;
    let res = client
        .post(format!("{}{SMS_PATH_AND_QUERY}", creds.endpoint))
        .header("x-ms-date", h.date)
        .header("x-ms-content-sha256", h.content_sha256)
        .header("Authorization", h.authorization)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("ACS SMS request failed: {}", e.without_url()))?;
    let status = res.status();
    if !status.is_success() {
        // ACS error bodies hold a code and message, never the key, so a
        // short prefix is safe to log.
        let text = res.text().await.unwrap_or_default();
        bail!(
            "ACS SMS returned {status}: {}",
            text.chars().take(300).collect::<String>()
        );
    }
    let json: serde_json::Value = res.json().await.unwrap_or_default();
    Ok(accepted_count(&json))
}

#[cfg(test)]
mod tests {
    use super::*;

    // "dGVzdGtleQ==" is base64 for "testkey".
    const CONN: &str = "endpoint=https://acs-test.communication.azure.com/;accesskey=dGVzdGtleQ==";

    #[test]
    fn parses_connection_string_and_redacts_debug() {
        let c = AcsCredentials::parse(CONN).unwrap();
        assert_eq!(c.endpoint, "https://acs-test.communication.azure.com");
        assert_eq!(c.key, b"testkey");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("dGVzdGtleQ"));
        assert!(dbg.contains("redacted"));
    }

    #[test]
    fn rejects_bad_connection_strings() {
        assert!(AcsCredentials::parse("accesskey=dGVzdGtleQ==").is_err());
        assert!(AcsCredentials::parse("endpoint=https://x.example/").is_err());
        assert!(
            AcsCredentials::parse("endpoint=http://x.example/;accesskey=dGVzdGtleQ==").is_err()
        );
        assert!(AcsCredentials::parse("endpoint=https://x.example/;accesskey=!!!").is_err());
    }

    #[test]
    fn signature_matches_an_independent_implementation() {
        // The expected values come from Python's hmac/hashlib/base64 run on the
        // same inputs, so this checks the wire format, not just consistency
        // with itself.
        let c = AcsCredentials::parse(CONN).unwrap();
        let body = br#"{"from":"+18005550100","message":"hi"}"#;
        let h = sign(
            &c,
            "/sms?api-version=2021-03-07",
            body,
            "Fri, 27 Nov 2026 12:00:00 GMT",
        )
        .unwrap();
        assert_eq!(h.content_sha256, EXPECTED_SHA);
        assert_eq!(
            h.authorization,
            format!("HMAC-SHA256 SignedHeaders=x-ms-date;host;x-ms-content-sha256&Signature={EXPECTED_SIG}")
        );
    }

    const EXPECTED_SHA: &str = "bWQ1+Kau4t0WrcMV6hjr3+83fCOyO1oDv1AxwuUC+kc=";
    const EXPECTED_SIG: &str = "65kQqIdzwLRyjLNfoMv728uoZy3zYDDxZnMsVmYcEpU=";

    #[test]
    fn body_and_acceptance_parsing() {
        let b = sms_body("+18005550100", &["+15555550123".into()], "hello");
        assert_eq!(b["smsRecipients"][0]["to"], "+15555550123");
        assert_eq!(b["message"], "hello");
        let resp = serde_json::json!({ "value": [
            { "to": "+1", "successful": true },
            { "to": "+2", "successful": false, "errorMessage": "nope" }
        ]});
        assert_eq!(accepted_count(&resp), 1);
        assert_eq!(accepted_count(&serde_json::json!({})), 0);
    }
}
