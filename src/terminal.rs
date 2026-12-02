// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use des::cipher::{Block, BlockCipherEncrypt, KeyInit};
use des::{TdesEde2, TdesEde3};
use zeroize::Zeroizing;

use crate::error::Error;

/// A merchant's terminal: the merchant id, terminal id and terminal key
/// Sadad issues with the contract.
///
/// The key signs every request.  It is never printed, and the cipher
/// built from it is wiped when the terminal is dropped.
#[derive(Clone)]
pub struct Terminal {
    merchant_id: String,
    terminal_id: String,
    key: Key,
}

#[derive(Clone)]
enum Key {
    /// A 24-byte key: three DES keys.
    Three(TdesEde3),
    /// A 16-byte key: the first DES key is used again as the third, as
    /// .NET's `TripleDES` does with a key of that length.
    Two(TdesEde2),
}

impl Terminal {
    /// A terminal, with its key as Sadad gives it: base64, of 24 bytes
    /// (or 16).  Surrounding whitespace is ignored.
    pub fn new(
        merchant_id: impl Into<String>,
        terminal_id: impl Into<String>,
        key: &str,
    ) -> Result<Self, Error> {
        let merchant_id = merchant_id.into();
        let terminal_id = terminal_id.into();
        if merchant_id.is_empty() {
            return Err(Error::InvalidArgument("empty merchant id"));
        }
        // The terminal id is the first of the fields joined by `;` and
        // signed.
        if terminal_id.is_empty() || terminal_id.contains(';') {
            return Err(Error::InvalidArgument(
                "terminal id must be non-empty and without `;`",
            ));
        }
        let raw =
            Zeroizing::new(STANDARD.decode(key.trim()).map_err(|_| {
                Error::InvalidArgument("terminal key: bad base64")
            })?);
        let key = match raw.len() {
            24 => TdesEde3::new_from_slice(&raw).map(Key::Three),
            16 => TdesEde2::new_from_slice(&raw).map(Key::Two),
            _ => {
                return Err(Error::InvalidArgument(
                    "terminal key must be 24 or 16 bytes",
                ));
            }
        }
        .map_err(|_| Error::InvalidArgument("terminal key"))?;
        Ok(Terminal {
            merchant_id,
            terminal_id,
            key,
        })
    }

    /// The merchant id (`MerchantId`).
    pub fn merchant_id(&self) -> &str {
        &self.merchant_id
    }

    /// The terminal id (`TerminalId`).
    pub fn terminal_id(&self) -> &str {
        &self.terminal_id
    }

    /// `SignData` for a payment request: `TerminalId;OrderId;Amount`.
    pub(crate) fn sign_request(&self, order_id: u64, amount: u64) -> String {
        let text = format!("{};{order_id};{amount}", self.terminal_id);
        self.encrypt(text.as_bytes())
    }

    /// `SignData` for a verify: the token.
    pub(crate) fn sign_token(&self, token: &str) -> String {
        self.encrypt(token.as_bytes())
    }

    /// TripleDES in ECB mode with PKCS #7 padding, then base64.
    fn encrypt(&self, plain: &[u8]) -> String {
        // PKCS #7 always pads, with a whole block when none is needed.
        let pad = 8 - plain.len() % 8;
        let mut buf = Zeroizing::new(Vec::with_capacity(plain.len() + pad));
        buf.extend_from_slice(plain);
        buf.resize(plain.len() + pad, pad as u8);
        let (blocks, rest) = buf.as_chunks_mut::<8>();
        debug_assert!(rest.is_empty());
        for b in blocks {
            let block: &mut Block<TdesEde3> = b.into();
            match &self.key {
                Key::Three(c) => c.encrypt_block(block),
                Key::Two(c) => c.encrypt_block(block),
            }
        }
        STANDARD.encode(&*buf)
    }
}

impl fmt::Debug for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal")
            .field("terminal_id", &self.terminal_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test keys only.  The expected values were made with OpenSSL's
    // des-ede3 and des-ede ciphers and agree with Node's.
    const KEY24: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcY";
    const KEY16: &str = "8OHSw7Sllod4aVpLPC0eDw==";

    fn t(key: &str) -> Terminal {
        Terminal::new("m", "24000000", key).unwrap()
    }

    #[test]
    fn signs_as_sadad_specifies() {
        let three = t(KEY24);
        let two = t(KEY16);
        assert_eq!(
            three.sign_request(1, 10000),
            "Xm8PcIZ7jdfIlTnULQsdTY9Ftb4j8WxO"
        );
        assert_eq!(
            two.sign_request(1, 10000),
            "QmQPuvWfzOthayyUe+yfvI62reJK/QUr"
        );
        // A whole block of padding after a whole block, and alone.
        assert_eq!(three.sign_token("abcdefgh"), "RUYJf0XvWxqPRbW+I/FsTg==");
        assert_eq!(two.sign_token("abcdefgh"), "s2gnuMLFQSCOtq3iSv0FKw==");
        assert_eq!(three.sign_token(""), "j0W1viPxbE4=");
        assert_eq!(two.sign_token(""), "jrat4kr9BSs=");
        let token = "2A1B3C4D5E6F0123456789ABCDEF00112233445566778899AA";
        assert_eq!(
            three.sign_token(token),
            "3olG6iYw3Wg1iI0PXLnaAvPDBrJCCs32bH42QVek+l++QK3/bFZiQ26Xz2U0PT\
             ql4YLtnGLFbWs="
        );
        assert_eq!(
            two.sign_token(token),
            "8VIrinjcPpmij6PlUVcp4/5kYe1WRByOb470gBl8+cgQH/JDAmQsEJKJdN2XGK\
             KtOAxllNGQVSY="
        );
    }

    #[test]
    fn checks_its_arguments() {
        let bad = |m: &str, t: &str, k: &str| {
            matches!(Terminal::new(m, t, k), Err(Error::InvalidArgument(_)))
        };
        assert!(bad("", "1", KEY24));
        assert!(bad("m", "", KEY24));
        assert!(bad("m", "1;2", KEY24));
        assert!(bad("m", "1", ""));
        assert!(bad("m", "1", "not base64!"));
        // 8 and 32 bytes.
        assert!(bad("m", "1", "AQIDBAUGBwg="));
        assert!(bad("m", "1", &STANDARD.encode([7u8; 32])));
        assert!(Terminal::new("m", "1", &format!(" {KEY24}\n")).is_ok());
    }

    #[test]
    fn debug_hides_the_key_and_merchant() {
        let shown = format!("{:?}", Terminal::new("m-77", "t-42", KEY24));
        assert!(shown.contains("t-42"), "{shown}");
        assert!(!shown.contains("m-77"), "{shown}");
        assert!(!shown.contains(KEY24) && !shown.contains("keys"), "{shown}");
    }
}
