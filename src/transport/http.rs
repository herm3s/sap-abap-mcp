use crate::config::SapConfig;
use crate::error::{AppError, Result};
use crate::transport::{AdtRequest, AdtResponse, AdtTransport, SessionMode};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, Response};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Mutex;
use url::Url;

pub struct HttpTransport {
    client_http: Client,
    base_url: String,
    auth_header: String,
    client: String,
    language: String,
    csrf_token: Mutex<String>,
}

impl HttpTransport {
    pub fn new(cfg: &SapConfig) -> Result<Self> {
        let client_http = Client::builder()
            .cookie_store(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(cfg.timeout_secs))
            .danger_accept_invalid_certs(cfg.insecure)
            .build()
            .map_err(|e| AppError::Config(format!("Failed to build HTTP client: {e}")))?;

        let credentials = format!("{}:{}", cfg.username, cfg.password);
        let auth_header = format!("Basic {}", STANDARD.encode(credentials));

        Ok(Self {
            client_http,
            base_url: cfg.url.trim_end_matches('/').to_string(),
            auth_header,
            client: cfg.client.clone(),
            language: cfg.language.clone(),
            csrf_token: Mutex::new(String::new()),
        })
    }

    fn build_url(&self, raw_url: &str, params: &[(String, String)]) -> Result<String> {
        let full = if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
            raw_url.to_string()
        } else if raw_url.starts_with('/') {
            format!("{}{}", self.base_url, raw_url)
        } else {
            format!("{}/{}", self.base_url, raw_url)
        };

        let mut parsed = Url::parse(&full)
            .map_err(|e| AppError::Validation(format!("Invalid ADT request URL '{full}': {e}")))?;

        {
            let mut pairs = parsed.query_pairs_mut();
            if !self.client.is_empty() {
                pairs.append_pair("sap-client", &self.client);
            }
            if !self.language.is_empty() {
                pairs.append_pair("sap-language", &self.language);
            }
            for (k, v) in params {
                pairs.append_pair(k, v);
            }
        }

        Ok(parsed.to_string())
    }

    async fn fetch_csrf(&self) -> Result<String> {
        let url = self.build_url("/sap/bc/adt/discovery", &[])?;
        let resp = self
            .client_http
            .get(&url)
            .header("Authorization", &self.auth_header)
            .header("X-CSRF-Token", "fetch")
            .header("Accept", "application/atomsvc+xml")
            .send()
            .await
            .map_err(|e| AppError::Http {
                status: 0,
                message: format!("CSRF discovery request failed: {e}"),
            })?;

        let status = resp.status().as_u16();
        let status_text = resp.status().canonical_reason().unwrap_or("").to_string();

        if status >= 400 {
            let body = resp.text().await.unwrap_or_default();
            return Err(AppError::Http {
                status,
                message: extract_error_message(status, &status_text, &body),
            });
        }

        let token = resp
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        Ok(token)
    }

    async fn send_once(
        &self,
        method: &Method,
        url: &str,
        req: &AdtRequest,
        csrf_token: Option<&str>,
    ) -> Result<Response> {
        let mut headers = HeaderMap::new();

        let auth_val = HeaderValue::from_str(&self.auth_header)
            .map_err(|e| AppError::Config(format!("Invalid Authorization header: {e}")))?;
        headers.insert(HeaderName::from_static("authorization"), auth_val);
        headers.insert(
            HeaderName::from_static("accept"),
            HeaderValue::from_static("*/*"),
        );

        let session_val = match req.session_mode {
            SessionMode::Stateful => "stateful",
            SessionMode::Stateless => "stateless",
        };
        headers.insert(
            HeaderName::from_static("x-sap-adt-sessiontype"),
            HeaderValue::from_static(session_val),
        );

        for (k, v) in &req.headers {
            let name = HeaderName::from_bytes(k.trim().as_bytes())
                .map_err(|e| AppError::Validation(format!("Invalid header name '{k}': {e}")))?;
            let value = HeaderValue::from_str(v).map_err(|e| {
                AppError::Validation(format!("Invalid header value for '{k}': {e}"))
            })?;
            headers.insert(name, value);
        }

        if let Some(tok) = csrf_token.filter(|t| !t.is_empty()) {
            let tok_val = HeaderValue::from_str(tok)
                .map_err(|e| AppError::Validation(format!("Invalid CSRF token header: {e}")))?;
            headers.insert(HeaderName::from_static("x-csrf-token"), tok_val);
        }

        let mut builder = self
            .client_http
            .request(method.clone(), url)
            .headers(headers);
        if let Some(body) = &req.body {
            builder = builder.body(body.clone());
        }

        builder.send().await.map_err(|e| AppError::Http {
            status: 0,
            message: format!("HTTP request to '{url}' failed: {e}"),
        })
    }
}

#[async_trait]
impl AdtTransport for HttpTransport {
    async fn request(&self, req: AdtRequest) -> Result<AdtResponse> {
        let method_upper = req.method.trim().to_ascii_uppercase();
        let method = Method::from_bytes(method_upper.as_bytes()).map_err(|e| {
            AppError::Validation(format!("Invalid HTTP method '{}': {e}", req.method))
        })?;

        let needs_csrf = !matches!(method_upper.as_str(), "GET" | "HEAD");
        let url = self.build_url(&req.url, &req.params)?;

        let csrf_opt = if needs_csrf {
            let mut guard = self.csrf_token.lock().await;
            if guard.is_empty() {
                *guard = self.fetch_csrf().await?;
            }
            Some(guard.clone())
        } else {
            None
        };

        let mut resp = self
            .send_once(&method, &url, &req, csrf_opt.as_deref())
            .await?;

        if needs_csrf && resp.status().as_u16() == 403 && is_csrf_required(resp.headers()) {
            let mut guard = self.csrf_token.lock().await;
            guard.clear();
            let refreshed = self.fetch_csrf().await?;
            *guard = refreshed.clone();
            drop(guard);

            resp = self
                .send_once(&method, &url, &req, Some(refreshed.as_str()))
                .await?;
        }

        let status = resp.status().as_u16();
        let status_text = resp.status().canonical_reason().unwrap_or("").to_string();
        let headers = collect_response_headers(resp.headers());
        let body = resp.text().await.map_err(|e| AppError::Http {
            status,
            message: format!("Failed to read HTTP response body: {e}"),
        })?;

        if status >= 400 {
            return Err(AppError::Http {
                status,
                message: extract_error_message(status, &status_text, &body),
            });
        }

        Ok(AdtResponse {
            status,
            status_text,
            headers,
            body,
        })
    }

    async fn close(&self) {
        self.csrf_token.lock().await.clear();
    }
}

fn is_csrf_required(headers: &HeaderMap) -> bool {
    headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().eq_ignore_ascii_case("required"))
        .unwrap_or(false)
}

fn collect_response_headers(raw: &HeaderMap) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for (k, v) in raw.iter() {
        let key = k.as_str().to_ascii_lowercase();
        let val = String::from_utf8_lossy(v.as_bytes()).into_owned();
        map.entry(key)
            .and_modify(|existing| {
                existing.push_str("; ");
                existing.push_str(&val);
            })
            .or_insert(val);
    }
    map
}

pub(crate) fn extract_error_message(status: u16, status_text: &str, body: &str) -> String {
    static MSG_RE: OnceLock<Regex> = OnceLock::new();
    let msg_re = MSG_RE.get_or_init(|| {
        Regex::new(r"(?is)<(?:[a-zA-Z0-9_-]+:)?message(?:\s[^>]*)?>([\s\S]*?)</(?:[a-zA-Z0-9_-]+:)?message>")
            .expect("valid message regex")
    });

    if let Some(caps) = msg_re.captures(body) {
        let decoded = decode_xml_entities(&caps[1]);
        let collapsed = collapse_whitespace(&decoded);
        if !collapsed.is_empty() {
            return truncate_chars(&collapsed, 300);
        }
    }

    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").expect("valid tag regex"));
    let stripped = tag_re.replace_all(body, " ");
    let decoded = decode_xml_entities(&stripped);
    let collapsed = collapse_whitespace(&decoded);

    if !collapsed.is_empty() {
        truncate_chars(&collapsed, 300)
    } else if !status_text.trim().is_empty() {
        status_text.trim().to_string()
    } else {
        format!("HTTP {status}")
    }
}

fn decode_xml_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        input.to_string()
    } else {
        let end = input
            .char_indices()
            .nth(max_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(input.len());
        format!("{}...", &input[..end])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConnectionType;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_config(base_url: String) -> SapConfig {
        SapConfig {
            url: base_url,
            client: "100".into(),
            username: "TESTUSER".into(),
            password: "secret".into(),
            language: "EN".into(),
            connection_type: ConnectionType::Http,
            sysnr: "00".into(),
            readonly: false,
            write_packages: vec!["Z*".into(), "$TMP".into()],
            require_transport: true,
            insecure: false,
            timeout_secs: 5,
            enho_runner_class: "ZCL_ENH_SOURCE_RUN".into(),
            enable_enho_write: false,
            disable_sql: false,
            sql_allowed_tables: vec![],
            sql_blocked_tables: vec![],
        }
    }

    #[tokio::test]
    async fn appends_client_language_and_custom_query_params() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sap/bc/adt/programs/programs/ZTEST"))
            .and(query_param("sap-client", "100"))
            .and(query_param("sap-language", "EN"))
            .and(query_param("version", "workingArea"))
            .and(header("x-sap-adt-sessiontype", "stateless"))
            .and(header("accept", "*/*"))
            .respond_with(ResponseTemplate::new(200).set_body_string("REPORT ztest."))
            .expect(1)
            .mount(&server)
            .await;

        let transport = HttpTransport::new(&test_config(server.uri())).unwrap();
        let resp = transport
            .request(
                AdtRequest::get("/sap/bc/adt/programs/programs/ZTEST")
                    .with_param("version", "workingArea"),
            )
            .await
            .unwrap();

        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, "REPORT ztest.");
    }

    #[tokio::test]
    async fn sets_stateful_header_and_custom_accept_without_duplication() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sap/bc/adt/oo/classes/ZCL_TEST"))
            .and(header("x-sap-adt-sessiontype", "stateful"))
            .and(header("accept", "application/xml"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<class/>"))
            .expect(1)
            .mount(&server)
            .await;

        let transport = HttpTransport::new(&test_config(server.uri())).unwrap();
        let resp = transport
            .request(
                AdtRequest::get("/sap/bc/adt/oo/classes/ZCL_TEST")
                    .stateful()
                    .with_header("Accept", "application/xml"),
            )
            .await
            .unwrap();

        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, "<class/>");
    }

    #[tokio::test]
    async fn fetches_csrf_and_retries_once_on_403_required() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/sap/bc/adt/discovery"))
            .and(header("x-csrf-token", "fetch"))
            .and(header("accept", "application/atomsvc+xml"))
            .respond_with(ResponseTemplate::new(200).insert_header("x-csrf-token", "token-1"))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/sap/bc/adt/discovery"))
            .and(header("x-csrf-token", "fetch"))
            .and(header("accept", "application/atomsvc+xml"))
            .respond_with(ResponseTemplate::new(200).insert_header("x-csrf-token", "token-2"))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sap/bc/adt/programs/programs/ZTEST"))
            .and(header("x-csrf-token", "token-1"))
            .respond_with(
                ResponseTemplate::new(403)
                    .insert_header("X-CSRF-Token", "Required")
                    .set_body_string("CSRF token validation failed"),
            )
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sap/bc/adt/programs/programs/ZTEST"))
            .and(header("x-csrf-token", "token-2"))
            .and(header("x-sap-adt-sessiontype", "stateful"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<ok/>"))
            .expect(1)
            .mount(&server)
            .await;

        let transport = HttpTransport::new(&test_config(server.uri())).unwrap();
        let resp = transport
            .request(
                AdtRequest::post("/sap/bc/adt/programs/programs/ZTEST")
                    .stateful()
                    .with_body("<source/>"),
            )
            .await
            .unwrap();

        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, "<ok/>");
    }

    #[tokio::test]
    async fn parses_http_423_locked_exception_message() {
        let server = MockServer::start().await;
        let lock_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<exc:exception xmlns:exc="http://www.sap.com/abapxml/types/communication">
  <namespace id="com.sap.adt"/>
  <type id="ExceptionResourceLocked"/>
  <message lang="EN">Object ZTEST is currently locked by user DEVELOPER &amp; cannot be edited.</message>
</exc:exception>"#;

        Mock::given(method("GET"))
            .and(path("/sap/bc/adt/discovery"))
            .respond_with(ResponseTemplate::new(200).insert_header("x-csrf-token", "tok"))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sap/bc/adt/programs/programs/ZTEST"))
            .respond_with(ResponseTemplate::new(423).set_body_string(lock_xml))
            .expect(1)
            .mount(&server)
            .await;

        let transport = HttpTransport::new(&test_config(server.uri())).unwrap();
        let err = transport
            .request(
                AdtRequest::post("/sap/bc/adt/programs/programs/ZTEST")
                    .with_param("_action", "LOCK"),
            )
            .await
            .unwrap_err();

        match err {
            AppError::Http { status, message } => {
                assert_eq!(status, 423);
                assert_eq!(
                    message,
                    "Object ZTEST is currently locked by user DEVELOPER & cannot be edited."
                );
            }
            other => panic!("Expected AppError::Http, got {other:?}"),
        }
    }
}
