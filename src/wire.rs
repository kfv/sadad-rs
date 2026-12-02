// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

//! The wire format, without a transport: for callers that send requests
//! through an HTTP client of their own.
//!
//! Each call is a function here returning a [`Call`]: the path to append
//! to the base URL, the signed JSON body, and how to read the answer.
//! [`Client`](crate::Client) sends through the same code, so the two
//! can't drift apart.  To make one yourself:
//!
//! 1. POST [`Call::body`] to `base URL + `[`Call::path`], with
//!    `Content-Type: application/json` and `Accept: application/json`.
//! 2. Read at most [`MAX_RESPONSE_BYTES`] of the response.
//! 3. Hand the status and body to [`Call::decode`], which applies the
//!    rules described at the crate root.
//!
//! ```
//! use std::time::{Duration, UNIX_EPOCH};
//! use sadad::{PaymentRequest, Terminal, wire};
//!
//! # let key = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcY";
//! let terminal = Terminal::new("merchant-id", "terminal-id", key)?;
//! let req = PaymentRequest::new(1001, 250_000, "https://shop.example/back");
//! let now = UNIX_EPOCH + Duration::from_secs(1_764_677_045);
//! let call = wire::payment_request(&terminal, &req, now)?;
//! assert_eq!(call.path(), "/api/v0/Request/PaymentRequest");
//! // ... send it, then:
//! let token = call.decode(200, br#"{"ResCode":0,"Token":"T1"}"#)?;
//! assert_eq!(
//!     wire::purchase_url(wire::DEFAULT_BASE_URL, &token),
//!     "https://sadad.shaparak.ir/Purchase?Token=T1"
//! );
//! # Ok::<(), sadad::Error>(())
//! ```

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::de::{opt_int, opt_text};
use crate::error::{ApiError, Error};
use crate::payment::{
    Account, CardHolderCheck, Multiplexing, PaymentRequest, Split, Token,
};
use crate::terminal::Terminal;
use crate::verify::{Verified, VerifyStatus};

/// Sadad's production host, which serves both the API and the payment
/// page.
pub const DEFAULT_BASE_URL: &str = "https://sadad.shaparak.ir";

/// Path of the payment request.
pub const PAYMENT_REQUEST_PATH: &str = "/api/v0/Request/PaymentRequest";

/// Path of the verify.
pub const VERIFY_PATH: &str = "/api/v0/Advice/Verify";

/// Path of the payment page, which the customer's browser is sent to with
/// the token.
pub const PURCHASE_PATH: &str = "/Purchase";

/// Upper bound on a response body.  Sadad's answers are a few hundred
/// bytes.
pub const MAX_RESPONSE_BYTES: usize = 64 << 10;

/// The largest number Sadad's `Number(Long)` fields hold.
const LONG_MAX: u64 = i64::MAX as u64;

/// One call, ready to send.  See the [module docs](self).
pub struct Call<Resp> {
    path: &'static str,
    body: Vec<u8>,
    decode: fn(u16, &[u8]) -> Result<Resp, Error>,
}

impl<Resp> Call<Resp> {
    /// The path to append to the base URL.
    pub fn path(&self) -> &'static str {
        self.path
    }

    /// The body's `Content-Type`.
    pub fn content_type(&self) -> &'static str {
        "application/json"
    }

    /// The JSON body, signed with the terminal key.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// The response, classified as the crate root describes.
    pub fn decode(&self, status: u16, body: &[u8]) -> Result<Resp, Error> {
        (self.decode)(status, body)
    }
}

impl<Resp> fmt::Debug for Call<Resp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

// ---- The calls. ----

/// `PaymentRequest`: asks for a token, as
/// [`Client::payment_request`](crate::Client::payment_request).  `now` is
/// sent as `LocalDateTime`.
///
/// Refused before sending: an order id or amount beyond Sadad's
/// `Number(Long)`; `AdditionalData` with anything but ASCII letters and
/// digits; a national code that isn't ten digits; an IBAN that isn't `IR`
/// and 24 digits; and amount shares that don't add up to the amount.
pub fn payment_request(
    terminal: &Terminal,
    req: &PaymentRequest,
    now: SystemTime,
) -> Result<Call<Token>, Error> {
    if req.order_id > LONG_MAX || req.amount > LONG_MAX {
        return Err(Error::InvalidArgument("order id or amount too large"));
    }
    if req.user_id.is_some_and(|u| u > LONG_MAX) {
        return Err(Error::InvalidArgument("user id too large"));
    }
    if let Some(a) = &req.additional_data
        && !a.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(Error::InvalidArgument(
            "additional data must be ASCII letters and digits",
        ));
    }
    let (pan_auth, national_code, card_holder_identity) = match &req.card_holder
    {
        None => (None, None, None),
        Some(CardHolderCheck::NationalCode(c)) => {
            if c.len() != 10 || !c.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::InvalidArgument(
                    "national code must be ten digits",
                ));
            }
            (Some(1), Some(c.as_str()), None)
        }
        Some(CardHolderCheck::Mobile(m)) => (Some(2), None, Some(m.as_str())),
    };
    let multiplexing = req
        .multiplexing
        .as_ref()
        .map(|m| multiplexing(m, req.amount))
        .transpose()?;
    let body = RequestBody {
        merchant_id: terminal.merchant_id(),
        terminal_id: terminal.terminal_id(),
        amount: req.amount,
        order_id: req.order_id,
        local_date_time: timestamp(now)?,
        return_url: &req.return_url,
        sign_data: terminal.sign_request(req.order_id, req.amount),
        additional_data: req.additional_data.as_deref(),
        multiplexing_data: multiplexing,
        user_id: req.user_id,
        application_name: req.application_name.as_deref(),
        pan_authentication_type: pan_auth,
        national_code,
        card_holder_identity,
    };
    Ok(Call {
        path: PAYMENT_REQUEST_PATH,
        body: to_json(&body)?,
        decode: decode_request,
    })
}

/// `Verify`: settles a payment, as
/// [`Client::verify`](crate::Client::verify).
pub fn verify(terminal: &Terminal, token: &Token) -> Call<Verified> {
    #[derive(Serialize)]
    #[serde(rename_all = "PascalCase")]
    struct VerifyBody<'a> {
        token: &'a str,
        sign_data: String,
    }
    let body = VerifyBody {
        token: token.as_str(),
        sign_data: terminal.sign_token(token.as_str()),
    };
    Call {
        path: VERIFY_PATH,
        // Two strings: serialising cannot fail.
        body: serde_json::to_vec(&body).unwrap_or_default(),
        decode: decode_verify,
    }
}

/// The payment page for `token`, on Sadad's host at `base_url`: where the
/// customer's browser goes next, by a plain GET.
pub fn purchase_url(base_url: &str, token: &Token) -> String {
    let mut url = String::from(base_url.trim_end_matches('/'));
    url.push_str(PURCHASE_PATH);
    url.push_str("?Token=");
    for &b in token.as_str().as_bytes() {
        match b {
            b'-' | b'.' | b'_' | b'~' => url.push(char::from(b)),
            b if b.is_ascii_alphanumeric() => url.push(char::from(b)),
            b => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                url.push('%');
                url.push(char::from(HEX[usize::from(b >> 4)]));
                url.push(char::from(HEX[usize::from(b & 15)]));
            }
        }
    }
    url
}

// ---- Encoding. ----

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct RequestBody<'a> {
    merchant_id: &'a str,
    terminal_id: &'a str,
    amount: u64,
    order_id: u64,
    local_date_time: String,
    return_url: &'a str,
    sign_data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_data: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    multiplexing_data: Option<MultiplexingBody<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pan_authentication_type: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    national_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    card_holder_identity: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct MultiplexingBody<'a> {
    r#type: &'static str,
    multiplexing_rows: Vec<RowBody<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct RowBody<'a> {
    iban_number: AccountBody<'a>,
    value: u64,
}

#[derive(Serialize)]
#[serde(untagged)]
enum AccountBody<'a> {
    Row(u32),
    Iban(&'a str),
}

fn multiplexing(
    m: &Multiplexing,
    amount: u64,
) -> Result<MultiplexingBody<'_>, Error> {
    let mut rows = Vec::with_capacity(m.shares.len());
    let mut sum = 0u64;
    for s in &m.shares {
        let account = match &s.account {
            Account::Row(r) => AccountBody::Row(*r),
            Account::Iban(i) => {
                let digits = i.strip_prefix("IR").unwrap_or_default();
                if digits.len() != 24
                    || !digits.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(Error::InvalidArgument(
                        "IBAN must be IR and 24 digits",
                    ));
                }
                AccountBody::Iban(i)
            }
        };
        if s.value > LONG_MAX {
            return Err(Error::InvalidArgument("share too large"));
        }
        sum = sum.saturating_add(s.value);
        rows.push(RowBody {
            iban_number: account,
            value: s.value,
        });
    }
    // Section 6.2.3.3: shares given as amounts add up to the amount.
    if m.split == Split::Amount && sum != amount {
        return Err(Error::InvalidArgument(
            "amount shares must add up to the amount",
        ));
    }
    Ok(MultiplexingBody {
        r#type: m.split.as_str(),
        multiplexing_rows: rows,
    })
}

fn to_json<T: Serialize>(v: &T) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(v)
        .map_err(|_| Error::InvalidArgument("cannot encode the request"))
}

/// `LocalDateTime`: UTC in RFC 3339 with milliseconds,
/// `2026-12-02T12:04:05.000Z`, which is what Sadad has been seen
/// accepting.
fn timestamp(t: SystemTime) -> Result<String, Error> {
    let since = t
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::InvalidArgument("time before 1970"))?;
    let secs = since.as_secs();
    let days = i64::try_from(secs / 86_400)
        .map_err(|_| Error::InvalidArgument("time out of range"))?;
    let (y, m, d) = civil(days);
    if !(1970..=9999).contains(&y) {
        return Err(Error::InvalidArgument("time out of range"));
    }
    let s = secs % 86_400;
    Ok(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        s / 60 % 60,
        s % 60,
        since.subsec_millis()
    ))
}

/// The proleptic Gregorian date `days` after 1970-01-01, counting in
/// 400-year eras of 146097 days from 0000-03-01, so that each leap day
/// falls at the end of its year.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

// ---- Decoding. ----

#[derive(Deserialize)]
struct RequestAnswer {
    #[serde(rename = "ResCode", alias = "resCode", default)]
    #[serde(deserialize_with = "opt_int")]
    res_code: Option<i64>,
    #[serde(rename = "Token", alias = "token", default)]
    #[serde(deserialize_with = "opt_text")]
    token: Option<String>,
    #[serde(rename = "Description", alias = "description", default)]
    #[serde(deserialize_with = "opt_text")]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VerifyAnswer {
    #[serde(alias = "resCode", default, deserialize_with = "opt_int")]
    res_code: Option<i64>,
    #[serde(alias = "amount", default, deserialize_with = "opt_int")]
    amount: Option<u64>,
    #[serde(alias = "orderId", default, deserialize_with = "opt_int")]
    order_id: Option<u64>,
    #[serde(alias = "retrivalRefNo", default, deserialize_with = "opt_text")]
    retrival_ref_no: Option<String>,
    #[serde(alias = "systemTraceNo", default, deserialize_with = "opt_text")]
    system_trace_no: Option<String>,
    #[serde(alias = "transactionDate", default, deserialize_with = "opt_text")]
    transaction_date: Option<String>,
    #[serde(
        alias = "cardHolderFullName",
        default,
        deserialize_with = "opt_text"
    )]
    card_holder_full_name: Option<String>,
    #[serde(alias = "description", default, deserialize_with = "opt_text")]
    description: Option<String>,
}

/// Reads the JSON answer.  A body that isn't one is a decode error when
/// the status says success, and a plain API error when it doesn't.
fn answer<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|source| {
        if (200..300).contains(&status) {
            Error::Decode { status, source }
        } else {
            Error::Api(ApiError {
                status,
                res_code: None,
                description: None,
            })
        }
    })
}

fn refused(
    status: u16,
    res_code: Option<i64>,
    description: Option<String>,
) -> Error {
    Error::Api(ApiError {
        status,
        res_code,
        description,
    })
}

fn decode_request(status: u16, body: &[u8]) -> Result<Token, Error> {
    let a: RequestAnswer = answer(status, body)?;
    if !(200..300).contains(&status) || a.res_code != Some(0) {
        return Err(refused(status, a.res_code, a.description));
    }
    match a.token {
        Some(t) => Ok(Token::new(t)),
        None => Err(Error::UnexpectedValue {
            status,
            what: "no token with ResCode 0",
        }),
    }
}

fn decode_verify(status: u16, body: &[u8]) -> Result<Verified, Error> {
    let a: VerifyAnswer = answer(status, body)?;
    let status_of = match a.res_code {
        _ if !(200..300).contains(&status) => None,
        Some(0) => Some(VerifyStatus::Verified),
        Some(100) => Some(VerifyStatus::AlreadyVerified),
        _ => None,
    };
    let Some(verify_status) = status_of else {
        return Err(refused(status, a.res_code, a.description));
    };
    Ok(Verified {
        status: verify_status,
        amount: a.amount,
        order_id: a.order_id,
        retrieval_ref_no: a.retrival_ref_no,
        system_trace_no: a.system_trace_no,
        transaction_date: a.transaction_date,
        card_holder_name: a.card_holder_full_name,
        description: a.description,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;

    const KEY: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcY";

    fn terminal() -> Terminal {
        Terminal::new("000000140336964", "24000000", KEY).unwrap()
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn body(call: &Call<Token>) -> Value {
        serde_json::from_slice(call.body()).unwrap()
    }

    #[test]
    fn dates() {
        for (secs, want) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400, "2000-02-29T00:00:00.000Z"),
            (1_709_164_800, "2024-02-29T00:00:00.000Z"),
            (4_107_542_400, "2100-03-01T00:00:00.000Z"),
            (1_764_677_045, "2025-12-02T12:04:05.000Z"),
        ] {
            assert_eq!(timestamp(at(secs)).unwrap(), want, "{secs}");
        }
        let ms = at(1_764_677_045) + Duration::from_millis(7);
        assert_eq!(timestamp(ms).unwrap(), "2025-12-02T12:04:05.007Z");
        assert!(timestamp(UNIX_EPOCH - Duration::from_secs(1)).is_err());
        assert!(timestamp(at(253_402_300_800)).is_err());
    }

    /// Each day's date is the day after the one before.
    #[test]
    fn civil_counts_every_day() {
        let leap = |y: i64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let (mut y, mut m, mut d) = (1970, 1, 1);
        for days in 0..(400 * 366) {
            assert_eq!(civil(days), (y, m, d), "{days}");
            let len = match m {
                2 if leap(y) => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            d += 1;
            if d > len {
                (m, d) = (m + 1, 1);
                if m > 12 {
                    (y, m) = (y + 1, 1);
                }
            }
        }
    }

    #[test]
    fn the_least_request() {
        let req = PaymentRequest::new(1, 10000, "https://shop.example/back");
        let call =
            payment_request(&terminal(), &req, at(1_764_677_045)).unwrap();
        assert_eq!(call.path(), PAYMENT_REQUEST_PATH);
        assert_eq!(call.content_type(), "application/json");
        // Field order as in the guide.
        assert_eq!(
            std::str::from_utf8(call.body()).unwrap(),
            r#"{"MerchantId":"000000140336964","TerminalId":"24000000","#
                .to_owned()
                + r#""Amount":10000,"OrderId":1,"#
                + r#""LocalDateTime":"2025-12-02T12:04:05.000Z","#
                + r#""ReturnUrl":"https://shop.example/back","#
                + r#""SignData":"Xm8PcIZ7jdfIlTnULQsdTY9Ftb4j8WxO"}"#
        );
        assert!(!format!("{call:?}").contains("SignData"));
    }

    #[test]
    fn every_field() {
        let mut req = PaymentRequest::new(9, 1000, "https://x.example/");
        req.additional_data = Some("abc123".into());
        req.user_id = Some(989_121_234_567);
        req.application_name = Some("shop".into());
        req.card_holder =
            Some(CardHolderCheck::NationalCode("0012345678".into()));
        req.multiplexing = Some(Multiplexing::new(
            Split::Amount,
            vec![
                crate::Share::new(Account::Row(1), 600),
                crate::Share::new(
                    Account::Iban("IR820540102680020817909002".into()),
                    400,
                ),
            ],
        ));
        let call = payment_request(&terminal(), &req, at(0)).unwrap();
        let mut got = body(&call);
        for k in ["SignData", "LocalDateTime"] {
            got.as_object_mut().unwrap().remove(k);
        }
        assert_eq!(
            got,
            json!({
                "MerchantId": "000000140336964",
                "TerminalId": "24000000",
                "Amount": 1000,
                "OrderId": 9,
                "ReturnUrl": "https://x.example/",
                "AdditionalData": "abc123",
                "MultiplexingData": {
                    "Type": "Amount",
                    "MultiplexingRows": [
                        {"IbanNumber": 1, "Value": 600},
                        {"IbanNumber": "IR820540102680020817909002",
                         "Value": 400},
                    ],
                },
                "UserId": 989_121_234_567u64,
                "ApplicationName": "shop",
                "PanAuthenticationType": 1,
                "NationalCode": "0012345678",
            })
        );

        req.card_holder = Some(CardHolderCheck::Mobile("09121234567".into()));
        req.multiplexing = Some(Multiplexing::new(
            Split::Percentage,
            vec![crate::Share::new(Account::Row(2), 50)],
        ));
        let got = body(&payment_request(&terminal(), &req, at(0)).unwrap());
        assert_eq!(got["PanAuthenticationType"], 2);
        assert_eq!(got["CardHolderIdentity"], "09121234567");
        assert!(got.get("NationalCode").is_none());
        assert_eq!(got["MultiplexingData"]["Type"], "Percentage");
    }

    #[test]
    fn refusals() {
        let t = terminal();
        let base = PaymentRequest::new(1, 100, "https://x.example/");
        let cases: Vec<fn(&mut PaymentRequest)> = vec![
            |r| r.order_id = LONG_MAX + 1,
            |r| r.amount = u64::MAX,
            |r| r.user_id = Some(u64::MAX),
            |r| r.additional_data = Some("a b".into()),
            |r| r.additional_data = Some("سلام".into()),
            |r| {
                r.card_holder =
                    Some(CardHolderCheck::NationalCode("123456789".into()))
            },
            |r| {
                r.card_holder =
                    Some(CardHolderCheck::NationalCode("012345678x".into()))
            },
            |r| r.multiplexing = Some(Multiplexing::whole(Account::Row(1), 99)),
            |r| {
                r.multiplexing = Some(Multiplexing::whole(
                    Account::Iban("820540102680020817909002".into()),
                    100,
                ))
            },
            |r| {
                r.multiplexing = Some(Multiplexing::whole(
                    Account::Iban("IR8205401026800208179090".into()),
                    100,
                ))
            },
            |r| {
                r.multiplexing = Some(Multiplexing::new(
                    Split::Amount,
                    vec![
                        crate::Share::new(Account::Row(1), u64::MAX),
                        crate::Share::new(Account::Row(2), 101),
                    ],
                ))
            },
        ];
        for (i, f) in cases.iter().enumerate() {
            let mut r = base.clone();
            f(&mut r);
            assert!(
                matches!(
                    payment_request(&t, &r, at(0)),
                    Err(Error::InvalidArgument(_))
                ),
                "case {i}"
            );
        }
        let mut r = base.clone();
        r.order_id = LONG_MAX;
        r.amount = LONG_MAX;
        assert!(payment_request(&t, &r, at(0)).is_ok());
    }

    #[test]
    fn verify_signs_the_token() {
        let token =
            Token::new("2A1B3C4D5E6F0123456789ABCDEF00112233445566778899AA");
        let call = verify(&terminal(), &token);
        assert_eq!(call.path(), VERIFY_PATH);
        let got: Value = serde_json::from_slice(call.body()).unwrap();
        assert_eq!(
            got,
            json!({
                "Token": token.as_str(),
                "SignData": "3olG6iYw3Wg1iI0PXLnaAvPDBrJCCs32bH42QVek+l++QK3/\
                             bFZiQ26Xz2U0PTql4YLtnGLFbWs=",
            })
        );
    }

    #[test]
    fn purchase_urls() {
        let t = Token::new("a+b/c=");
        assert_eq!(
            purchase_url("https://sadad.shaparak.ir/", &t),
            "https://sadad.shaparak.ir/Purchase?Token=a%2Bb%2Fc%3D"
        );
    }

    fn decode_req(status: u16, body: &str) -> Result<Token, Error> {
        decode_request(status, body.as_bytes())
    }

    #[test]
    fn request_answers() {
        assert_eq!(
            decode_req(200, r#"{"ResCode":"0","Token":"T","Description":""}"#)
                .unwrap(),
            Token::new("T")
        );
        assert_eq!(
            decode_req(200, r#"{"resCode":0,"token":"T"}"#).unwrap(),
            Token::new("T")
        );
        let api = |r: Result<Token, Error>| match r {
            Err(Error::Api(e)) => (e.status, e.res_code, e.description),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            api(decode_req(
                200,
                r#"{"ResCode":1011,"Description":"تکراری"}"#
            )),
            (200, Some(1011), Some("تکراری".into()))
        );
        assert_eq!(api(decode_req(200, "{}")), (200, None, None));
        // A failing status wins over a ResCode of 0.
        assert_eq!(
            api(decode_req(500, r#"{"ResCode":0,"Token":"T"}"#)),
            (500, Some(0), None)
        );
        assert_eq!(api(decode_req(502, "<html>")), (502, None, None));
        assert!(matches!(
            decode_req(200, "<html>"),
            Err(Error::Decode { status: 200, .. })
        ));
        assert!(matches!(
            decode_req(200, r#"{"ResCode":0,"Token":""}"#),
            Err(Error::UnexpectedValue { status: 200, .. })
        ));
    }

    #[test]
    fn verify_answers() {
        let v = decode_verify(
            200,
            br#"{"ResCode":0,"Amount":"10000","Description":"ok",
                 "RetrivalRefNo":"000123456789","SystemTraceNo":123456,
                 "OrderId":1,"TransactionDate":"2025/12/02 15:34:05",
                 "CardHolderFullName":"x"}"#,
        )
        .unwrap();
        assert_eq!(v.status, VerifyStatus::Verified);
        assert!(v.matches(1, 10000));
        assert_eq!(v.retrieval_ref_no.as_deref(), Some("000123456789"));
        assert_eq!(v.system_trace_no.as_deref(), Some("123456"));
        assert_eq!(v.transaction_date.as_deref(), Some("2025/12/02 15:34:05"));
        assert_eq!(v.card_holder_name.as_deref(), Some("x"));

        let again = decode_verify(200, br#"{"ResCode":100}"#).unwrap();
        assert_eq!(again.status, VerifyStatus::AlreadyVerified);
        assert!(!again.matches(1, 10000));

        for (status, body, code) in [
            (200, &br#"{"ResCode":-1}"#[..], Some(-1)),
            (200, br#"{"ResCode":101}"#, Some(101)),
            (200, br#"{}"#, None),
            (500, br#"{"ResCode":0}"#, Some(0)),
        ] {
            match decode_verify(status, body) {
                Err(Error::Api(e)) => assert_eq!(e.res_code, code),
                other => panic!("{other:?}"),
            }
        }
        assert!(matches!(
            decode_verify(200, br#"{"ResCode":0,"Amount":-5}"#),
            Err(Error::Decode { .. })
        ));
    }
}
