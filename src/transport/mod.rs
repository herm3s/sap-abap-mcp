pub mod http;
pub mod rfc;

use crate::error::Result;
use async_trait::async_trait;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionMode {
    #[default]
    Stateless,
    Stateful,
}

#[derive(Debug, Clone, Default)]
pub struct AdtRequest {
    pub method: String,
    pub url: String,
    pub params: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub session_mode: SessionMode,
}

impl AdtRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_string(),
            url: url.into(),
            ..Default::default()
        }
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self {
            method: "POST".to_string(),
            url: url.into(),
            ..Default::default()
        }
    }

    pub fn put(url: impl Into<String>) -> Self {
        Self {
            method: "PUT".to_string(),
            url: url.into(),
            session_mode: SessionMode::Stateful,
            ..Default::default()
        }
    }

    pub fn with_param(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.params.push((key.into(), value.into()));
        self
    }

    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }

    pub fn with_body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub fn stateful(mut self) -> Self {
        self.session_mode = SessionMode::Stateful;
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct AdtResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

#[async_trait]
pub trait AdtTransport: Send + Sync {
    async fn request(&self, req: AdtRequest) -> Result<AdtResponse>;
    async fn close(&self);
}
