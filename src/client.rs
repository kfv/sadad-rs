// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

use std::fmt;
use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use reqwest::Url;
use reqwest::header::{ACCEPT, CONTENT_TYPE};

use crate::error::Error;
use crate::payment::{PaymentRequest, Token};
use crate::terminal::Terminal;
use crate::verify::Verified;
use crate::wire::{self, Call, DEFAULT_BASE_URL, MAX_RESPONSE_BYTES};

/// Whole-request timeout used when the client builds its own HTTP client.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Connect timeout used when the client builds its own HTTP client.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

const USER_AGENT: &str = concat!("sadad/", env!("CARGO_PKG_VERSION"));

/// A Sadad IPG client.  It holds no credentials: each call takes the
/// [`Terminal`] it is for, so one client serves any number of them.
///
/// Cheap to clone; clones share the connection pool.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: Url,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Creates a client for Sadad's production host with default
    /// settings.
    pub fn new() -> Result<Self, Error> {
        Self::builder().build()
    }

    /// Starts configuring a client.
    pub fn builder() -> ClientBuilder {
        ClientBuilder {
            base_url: DEFAULT_BASE_URL.to_owned(),
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            http: None,
        }
    }

    /// The base URL requests are sent to.
    pub fn base_url(&self) -> &str {
        self.base.as_str()
    }

    /// `POST /api/v0/Request/PaymentRequest`: asks for a token to pay
    /// `req.amount` rial to `terminal` (section 6.2 of Sadad's guide).
    pub async fn payment_request(
        &self,
        terminal: &Terminal,
        req: &PaymentRequest,
    ) -> Result<Token, Error> {
        let call = wire::payment_request(terminal, req, SystemTime::now())?;
        self.send(&call).await
    }

    /// The payment page for `token` (section 6.3), to send the customer's
    /// browser to.
    pub fn purchase_url(&self, token: &Token) -> String {
        wire::purchase_url(self.base.as_str(), token)
    }

    /// `POST /api/v0/Advice/Verify`: settles the payment `token` opened,
    /// or says it was settled before (section 6.6).
    pub async fn verify(
        &self,
        terminal: &Terminal,
        token: &Token,
    ) -> Result<Verified, Error> {
        self.send(&wire::verify(terminal, token)).await
    }

    /// Sends one call and reads at most [`MAX_RESPONSE_BYTES`] of the
    /// answer.
    async fn send<Resp>(&self, call: &Call<Resp>) -> Result<Resp, Error> {
        let mut resp = self
            .http
            .post(self.url(call.path())?)
            .header(CONTENT_TYPE, call.content_type())
            .header(ACCEPT, "application/json")
            .body(call.body().to_vec())
            .send()
            .await
            .map_err(Error::Transport)?;
        let status = resp.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(Error::Transport)? {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(Error::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        call.decode(status, &body)
    }

    /// Appends the path's segments to the base URL.
    fn url(&self, path: &'static str) -> Result<Url, Error> {
        let mut url = self.base.clone();
        // Cannot fail: build() rejects cannot-be-a-base URLs.
        url.path_segments_mut()
            .map_err(|()| {
                Error::InvalidArgument("base URL cannot have a path")
            })?
            .pop_if_empty()
            .extend(path.strip_prefix('/').unwrap_or(path).split('/'));
        Ok(url)
    }
}

/// Configures a [`Client`].
pub struct ClientBuilder {
    base_url: String,
    timeout: Duration,
    connect_timeout: Duration,
    http: Option<reqwest::Client>,
}

impl fmt::Debug for ClientBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientBuilder")
            .field("base_url", &self.base_url)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("http", &self.http)
            .finish()
    }
}

impl ClientBuilder {
    /// Sends requests, and customers, somewhere other than
    /// [`DEFAULT_BASE_URL`].  Must be `https`, except for loopback hosts.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = url.into();
        self
    }

    /// Whole-request timeout.  Ignored if [`http_client`](Self::http_client)
    /// is set.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Connect timeout.  Ignored if [`http_client`](Self::http_client) is
    /// set.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Uses a preconfigured HTTP client, e.g. to set a proxy or share a
    /// connection pool.  Its timeouts apply instead of this builder's.
    pub fn http_client(mut self, client: reqwest::Client) -> Self {
        self.http = Some(client);
        self
    }

    /// Validates the settings and creates the client.
    pub fn build(self) -> Result<Client, Error> {
        let base = Url::parse(&self.base_url)
            .map_err(|_| Error::InvalidArgument("base URL does not parse"))?;
        if base.cannot_be_a_base()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::InvalidArgument(
                "base URL must be a plain scheme://host[/path]",
            ));
        }
        match base.scheme() {
            "https" => {}
            "http" if is_loopback(&base) => {}
            _ => return Err(Error::InvalidArgument("base URL must use https")),
        }
        let http = match self.http {
            Some(http) => http,
            None => reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .timeout(self.timeout)
                .connect_timeout(self.connect_timeout)
                .build()
                .map_err(Error::Transport)?,
        };
        Ok(Client { http, base })
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        Some(h) => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_checks() {
        let bad = |url: &str| {
            matches!(
                Client::builder().base_url(url).build(),
                Err(Error::InvalidArgument(_))
            )
        };
        assert!(bad("http://sadad.shaparak.ir"));
        assert!(bad("ftp://sadad.shaparak.ir"));
        assert!(bad("https://sadad.shaparak.ir/?x=1"));
        assert!(bad("https://sadad.shaparak.ir/#x"));
        assert!(bad("mailto:x@y"));
        assert!(bad("not a url"));
        for ok in [
            "http://127.0.0.1:8080",
            "http://[::1]:1",
            "http://localhost",
        ] {
            assert!(Client::builder().base_url(ok).build().is_ok(), "{ok}");
        }
    }

    #[test]
    fn paths() {
        let c = Client::builder()
            .base_url("https://example.test/proxy/")
            .build()
            .unwrap();
        let u = c.url(wire::VERIFY_PATH).unwrap();
        assert_eq!(
            u.as_str(),
            "https://example.test/proxy/api/v0/Advice/Verify"
        );
        assert_eq!(
            c.purchase_url(&Token::new("t")),
            "https://example.test/proxy/Purchase?Token=t"
        );
        assert_eq!(
            Client::new().unwrap().purchase_url(&Token::new("t")),
            "https://sadad.shaparak.ir/Purchase?Token=t"
        );
    }
}
