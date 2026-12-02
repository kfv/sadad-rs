// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

//! The customer's return to the merchant.

use std::fmt;

use crate::payment::Token;

/// What the customer's browser posts to the return URL after the payment
/// page, per section 6.5 of Sadad's guide.
///
/// This is the browser's word, and anyone can post it.  Use it to find
/// the payment, by order id and token, and to decide whether to verify;
/// only [`Client::verify`](crate::Client::verify) says whether the
/// customer paid.  Every field is as posted, if it was.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Callback {
    /// `OrderId`.
    pub order_id: Option<u64>,
    /// `ResCode`: 0 if the customer confirmed the payment, -1 if it
    /// failed (section 7.3).
    pub res_code: Option<i64>,
    /// `Token`.
    pub token: Option<Token>,
    /// `SwitchResCode`: the switch's answer.
    pub switch_res_code: Option<String>,
    /// `PrimaryAccNo`: the card number, masked.
    pub masked_card: Option<String>,
    /// `HashedCardNo`: a hash of the card number.
    pub hashed_card: Option<String>,
    /// `CardHolderFullName`.
    pub card_holder_name: Option<String>,
}

impl Callback {
    /// Reads an `application/x-www-form-urlencoded` body, as Sadad posts
    /// it.  Names are matched without regard to case, an empty value is
    /// taken as absent, and other names are ignored.  A name given twice
    /// is refused: which one counts would be anyone's guess.
    pub fn from_form(body: &[u8]) -> Result<Self, InvalidCallback> {
        let mut pairs = Vec::new();
        for item in body.split(|&b| b == b'&').filter(|i| !i.is_empty()) {
            let (k, v) = match item.iter().position(|&b| b == b'=') {
                Some(i) => (&item[..i], &item[i + 1..]),
                None => (item, &b""[..]),
            };
            pairs.push((unescape(k)?, unescape(v)?));
        }
        Self::from_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
    }

    /// Reads fields already decoded, e.g. by a web framework, under the
    /// same rules as [`from_form`](Self::from_form).
    pub fn from_pairs<'a>(
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, InvalidCallback> {
        let mut out = Callback::default();
        let mut seen = [false; 7];
        for (name, value) in pairs {
            let Some(i) = FIELDS
                .iter()
                .position(|f| f.eq_ignore_ascii_case(name.trim()))
            else {
                continue;
            };
            if std::mem::replace(&mut seen[i], true) {
                return Err(InvalidCallback("a field is given twice"));
            }
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let text = || Some(value.to_owned());
            match i {
                0 => {
                    out.order_id = Some(value.parse().map_err(|_| {
                        InvalidCallback("OrderId is not a number")
                    })?);
                }
                1 => {
                    out.res_code = Some(value.parse().map_err(|_| {
                        InvalidCallback("ResCode is not a number")
                    })?);
                }
                2 => out.token = Some(Token::new(value)),
                3 => out.switch_res_code = text(),
                4 => out.masked_card = text(),
                5 => out.hashed_card = text(),
                _ => out.card_holder_name = text(),
            }
        }
        Ok(out)
    }

    /// Whether the browser says the payment went through (`ResCode` 0):
    /// the cue to verify, not proof of payment.
    pub fn claims_success(&self) -> bool {
        self.res_code == Some(0)
    }
}

const FIELDS: [&str; 7] = [
    "OrderId",
    "ResCode",
    "Token",
    "SwitchResCode",
    "PrimaryAccNo",
    "HashedCardNo",
    "CardHolderFullName",
];

/// Decodes one name or value of a form: `+` is a space, `%XX` a byte, and
/// the result must be UTF-8.
fn unescape(s: &[u8]) -> Result<String, InvalidCallback> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let nibble = |j: usize| s.get(j).and_then(|&b| hex(b));
                let (Some(hi), Some(lo)) = (nibble(i + 1), nibble(i + 2))
                else {
                    return Err(InvalidCallback("bad %-escape in the form"));
                };
                out.push(hi << 4 | lo);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| InvalidCallback("form is not UTF-8"))
}

fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

/// A return the customer's browser posted that cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidCallback(&'static str);

impl fmt::Display for InvalidCallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid sadad return: {}", self.0)
    }
}

impl std::error::Error for InvalidCallback {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_sadad_posts() {
        let body = b"OrderId=1001&ResCode=0&Token=0001A2B%2Bc&\
                     SwitchResCode=00&PrimaryAccNo=603799******1234&\
                     HashedCardNo=AB12&CardHolderFullName=%D8%B9%D9%84%DB%8C+\
                     %D8%B1%D8%B6%D8%A7%DB%8C%DB%8C&Extra=1";
        let c = Callback::from_form(body).unwrap();
        assert_eq!(c.order_id, Some(1001));
        assert_eq!(c.res_code, Some(0));
        assert!(c.claims_success());
        assert_eq!(c.token, Some(Token::new("0001A2B+c")));
        assert_eq!(c.switch_res_code.as_deref(), Some("00"));
        assert_eq!(c.masked_card.as_deref(), Some("603799******1234"));
        assert_eq!(c.hashed_card.as_deref(), Some("AB12"));
        assert_eq!(c.card_holder_name.as_deref(), Some("علی رضایی"));
    }

    #[test]
    fn a_failure_needs_no_token() {
        let c = Callback::from_form(b"orderid=7&rescode=-1&token=").unwrap();
        assert_eq!((c.order_id, c.res_code), (Some(7), Some(-1)));
        assert_eq!(c.token, None);
        assert!(!c.claims_success());
        assert_eq!(Callback::from_form(b"").unwrap(), Callback::default());
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        for body in [
            &b"OrderId=1&OrderId=2"[..],
            b"OrderId=1&orderid=1",
            b"OrderId=x",
            b"OrderId=-1",
            b"ResCode=0.5",
            b"Token=%4",
            b"Token=%zz",
            b"Token=%ff",
        ] {
            assert!(
                Callback::from_form(body).is_err(),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn pairs_follow_the_same_rules() {
        let c =
            Callback::from_pairs([("ResCode", " 0 "), ("Token", "t")]).unwrap();
        assert!(c.claims_success());
        assert!(
            Callback::from_pairs([("Token", "a"), ("TOKEN", "b")]).is_err()
        );
    }
}
