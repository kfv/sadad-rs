// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

use std::fmt;

/// Errors returned by [`Client`](crate::Client) and by the calls in
/// [`wire`](crate::wire).
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Sadad answered, but not with a successful result.
    Api(ApiError),
    /// Sadad reported success (`ResCode` 0) without what success carries,
    /// e.g. a payment request with no token.
    UnexpectedValue {
        /// HTTP status of the response.
        status: u16,
        /// What was missing.
        what: &'static str,
    },
    /// The request never got a complete HTTP response: connection, TLS,
    /// timeout, or similar.  Sadad may still have acted on it.
    #[cfg(feature = "client")]
    Transport(reqwest::Error),
    /// A successful response's body was not the documented JSON.
    Decode {
        /// HTTP status of the response.
        status: u16,
        /// What failed to parse.
        source: serde_json::Error,
    },
    /// The response body was larger than
    /// [`MAX_RESPONSE_BYTES`](crate::MAX_RESPONSE_BYTES).
    ResponseTooLarge,
    /// A setting or argument was refused before anything was sent.
    InvalidArgument(&'static str),
}

// A cause is either returned by source() or written by Display, never both,
// or reporters that walk the chain print it twice.
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Api(e) => e.fmt(f),
            Error::UnexpectedValue { status, what } => {
                write!(f, "unexpected sadad result (HTTP {status}): {what}")
            }
            #[cfg(feature = "client")]
            Error::Transport(_) => f.write_str("sadad request failed"),
            Error::Decode { status, .. } => {
                write!(f, "cannot decode sadad response (HTTP {status})")
            }
            Error::ResponseTooLarge => write!(
                f,
                "sadad response exceeds {} bytes",
                crate::MAX_RESPONSE_BYTES
            ),
            Error::InvalidArgument(what) => {
                write!(f, "invalid sadad argument: {what}")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            #[cfg(feature = "client")]
            Error::Transport(e) => Some(e),
            Error::Decode { source, .. } => Some(source),
            Error::Api(_)
            | Error::UnexpectedValue { .. }
            | Error::ResponseTooLarge
            | Error::InvalidArgument(_) => None,
        }
    }
}

/// An unsuccessful answer from Sadad: its HTTP status, and its `ResCode`
/// and `Description` if the body had them.
///
/// [`RequestCode`](crate::RequestCode) and
/// [`VerifyCode`](crate::VerifyCode) name the codes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiError {
    /// HTTP status of the response.
    pub status: u16,
    /// `ResCode`.
    pub res_code: Option<i64>,
    /// `Description`, Sadad's text for the result, usually in Persian.
    pub description: Option<String>,
}

impl ApiError {
    /// `ResCode`, if the answer had one.
    pub fn res_code(&self) -> Option<i64> {
        self.res_code
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sadad API error: HTTP {}", self.status)?;
        if let Some(c) = self.res_code {
            write!(f, ", ResCode {c}")?;
        }
        if let Some(d) = &self.description {
            write!(f, " ({d:?})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ApiError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    /// Walks the chain like an error reporter and checks no level repeats
    /// its cause's text.
    fn assert_no_repeats(e: &Error) {
        let mut cur: &dyn std::error::Error = e;
        while let Some(next) = cur.source() {
            let (outer, inner) = (cur.to_string(), next.to_string());
            assert!(!outer.contains(&inner), "{outer:?} repeats {inner:?}");
            cur = next;
        }
    }

    #[test]
    fn chain_has_no_repeats() {
        let source = serde_json::from_str::<u8>("x").unwrap_err();
        let decode = Error::Decode {
            status: 200,
            source,
        };
        assert!(decode.source().is_some());
        assert_no_repeats(&decode);

        let api = Error::Api(ApiError {
            status: 200,
            res_code: Some(1011),
            description: Some("درخواست تکراری".into()),
        });
        assert!(api.source().is_none());
        assert_eq!(
            api.to_string(),
            "sadad API error: HTTP 200, ResCode 1011 (\"درخواست تکراری\")"
        );
        let bare = ApiError {
            status: 502,
            res_code: None,
            description: None,
        };
        assert_eq!(bare.to_string(), "sadad API error: HTTP 502");
    }
}
