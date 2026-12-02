// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

//! Unofficial client for the internet payment gateway (IPG) of
//! [Sadad](https://sadadpsp.ir), Bank Melli Iran's payment company: the
//! payment request, the redirect to the payment page, the customer's
//! return, and verification.  Not affiliated with or endorsed by Sadad.
//!
//! ```no_run
//! # #[cfg(feature = "client")]
//! # async fn f(return_body: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
//! use sadad::{Callback, Client, PaymentRequest, Terminal};
//!
//! let terminal = Terminal::new(
//!     "merchant-id",
//!     "terminal-id",
//!     &std::env::var("SADAD_TERMINAL_KEY")?,
//! )?;
//! let client = Client::new()?;
//!
//! // Ask for a token, and send the customer's browser to the payment page.
//! let req = PaymentRequest::new(1001, 250_000, "https://shop.example/back");
//! let token = client.payment_request(&terminal, &req).await?;
//! let page = client.purchase_url(&token);
//!
//! // The browser comes back with a POST to the return URL.  That is only
//! // the browser's word: verify with Sadad before acting on it.
//! let back = Callback::from_form(return_body)?;
//! if back.claims_success() {
//!     let verified = client.verify(&terminal, &token).await?;
//!     assert!(verified.matches(1001, 250_000));
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The calls follow Sadad's "راهنمای پیاده سازی فرآیند خرید درگاه پرداخت
//! اینترنتی" (purchase flow implementation guide), versions 1.10 and 1.11.
//!
//! # Semantics
//!
//! - Amounts are rial, as integers.
//! - [`Client::payment_request`] returns `Ok` only if the HTTP status is
//!   2xx, `ResCode` is 0 and there is a token.  Any other answer is
//!   [`Error::Api`]; [`ApiError::res_code`] gives Sadad's code, which
//!   [`RequestCode`] names.
//! - Order ids are the merchant's, and must be unique on the terminal:
//!   Sadad refuses a repeat (1011).  If a request's answer is lost, ask
//!   for a new token under a new order id rather than sending it again.
//! - The customer's return to `ReturnUrl` is an HTTP POST from their
//!   browser, which anyone can forge.  [`Callback`] reads it, but only
//!   [`Client::verify`] says whether the customer paid.
//! - A verify answered with `ResCode` 0 settles the payment, and one
//!   answered with 100 says it was settled before: both are `Ok`, told
//!   apart by [`Verified::status`].  Check the amount and order with
//!   [`Verified::matches`] before delivering.
//! - A payment not verified within 15 minutes goes back to the card.
//!   Sadad's guide asks merchants to repeat a verify that got no answer;
//!   a repeat is safe, as it answers 100.  For a verify, only `Ok` and
//!   [`Error::Api`] are answers: after any other error, ask again.
//! - Sadad only answers from IP addresses declared for the merchant, and
//!   refuses requests whose `LocalDateTime` is off (1018).  The client
//!   sends the current time.
//! - `SignData` is the TripleDES encryption, in ECB mode with PKCS #7
//!   padding, of the signed fields under the terminal key, as Sadad
//!   specifies.  Anyone with the key can start and verify payments on
//!   the terminal: [`Terminal`] never prints it, and it is wiped when
//!   dropped.
//! - Nothing is retried.  Requests time out after [`DEFAULT_TIMEOUT`]
//!   unless configured otherwise, and response bodies are capped at
//!   [`MAX_RESPONSE_BYTES`].
//!
//! # Features and TLS
//!
//! [`Client`] is the `client` feature, on by default through `rustls`,
//! which uses reqwest's rustls stack.  Disable default features and enable
//! `native-tls` to use the platform library instead (OpenSSL on FreeBSD).
//! The client needs one of the two; a build with `client` and neither
//! fails to compile.
//!
//! With no features at all the crate is the types and [`wire`]: paths,
//! signed request bodies and response decoding, for a caller that sends
//! requests through an HTTP client of its own.  Nothing then depends on
//! reqwest or tokio.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// build() only accepts https outside loopback, so without TLS the client
// could never reach Sadad.
#[cfg(all(
    feature = "client",
    not(any(feature = "rustls", feature = "native-tls"))
))]
compile_error!(
    "sadad's client needs a TLS backend: enable the `rustls` (default) or \
     `native-tls` feature"
);

/// An integer-coded enum that keeps values it does not know.
macro_rules! int_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $value:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
            /// A value not known to this version of the crate.
            Other(i64),
        }

        impl $name {
            /// Maps a wire value.
            pub fn from_code(code: i64) -> Self {
                match code {
                    $( $value => $name::$variant, )*
                    n => $name::Other(n),
                }
            }

            /// The wire value.
            pub fn code(self) -> i64 {
                match self {
                    $( $name::$variant => $value, )*
                    $name::Other(n) => n,
                }
            }
        }
    };
}

mod callback;
#[cfg(feature = "client")]
mod client;
mod de;
mod error;
mod payment;
mod terminal;
mod verify;

pub mod wire;

pub use callback::{Callback, InvalidCallback};
#[cfg(feature = "client")]
pub use client::{
    Client, ClientBuilder, DEFAULT_CONNECT_TIMEOUT, DEFAULT_TIMEOUT,
};
pub use error::{ApiError, Error};
pub use payment::{
    Account, CardHolderCheck, Multiplexing, PaymentRequest, RequestCode, Share,
    Split, Token,
};
#[cfg(feature = "client")]
pub use reqwest;
pub use terminal::Terminal;
pub use verify::{Verified, VerifyCode, VerifyStatus};
pub use wire::{DEFAULT_BASE_URL, MAX_RESPONSE_BYTES};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_enum_keeps_unknown_values() {
        assert_eq!(VerifyCode::from_code(100), VerifyCode::AlreadyVerified);
        assert_eq!(VerifyCode::from_code(7), VerifyCode::Other(7));
        for n in [i64::MIN, -1, 0, 100, 101, 7, i64::MAX] {
            assert_eq!(VerifyCode::from_code(n).code(), n);
            assert_eq!(RequestCode::from_code(n).code(), n);
        }
    }
}
