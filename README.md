# sadad

Unofficial Rust client for the internet payment gateway (IPG) of
[Sadad](https://sadadpsp.ir), Bank Melli Iran's payment company: the
payment request, the redirect to the payment page, the customer's return,
and verification.  Split payments and cardholder checks are covered.

Not affiliated with or endorsed by Sadad.

```toml
[dependencies]
sadad = "0.1"
```

```rust
use sadad::{Callback, Client, PaymentRequest, Terminal, Token};

let terminal = Terminal::new(merchant_id, terminal_id, &terminal_key)?;
let client = Client::new()?;

// Ask for a token, and send the customer's browser to the payment page.
let req = PaymentRequest::new(order_id, amount_rial, return_url);
let token = client.payment_request(&terminal, &req).await?;
let page = client.purchase_url(&token);

// The browser comes back with a POST to the return URL.  Verify before
// believing it.
let back = Callback::from_form(&return_body)?;
if back.claims_success() {
    let verified = client.verify(&terminal, &token).await?;
    if verified.matches(order_id, amount_rial) {
        // Paid.
    }
}
```

## Behaviour

- Amounts are rial.  `Terminal` holds the merchant id, terminal id and
  terminal key; the key signs every request and is never printed.  The
  client holds no credentials, so one serves any number of terminals.
- A payment request succeeds only with a 2xx status, `ResCode` 0 and a
  token.  Anything else is `Error::Api`, with Sadad's code;
  `RequestCode` names them.
- Order ids must be unique on the terminal.  If a request's answer is
  lost, start again under a new order id.
- The return to `ReturnUrl` is the browser's word.  `Callback` reads it;
  only a verify says whether the customer paid.
- A verify answered with `ResCode` 0 or 100 (verified before) is a
  success.  Check the amount and order with `Verified::matches`.  An
  unverified payment goes back to the card after 15 minutes, and a verify
  that got no answer can be repeated safely.
- Sadad answers only from the merchant's declared IP addresses, and
  checks the request's clock.
- Nothing is retried.  Requests time out after 30 seconds by default;
  responses are capped at 64 KiB.

## Features and TLS

The client is the `client` feature, on by default through `rustls`, which
uses reqwest's rustls stack.  For the platform library instead (OpenSSL on
FreeBSD):

```toml
sadad = { version = "0.1", default-features = false, features = ["native-tls"] }
```

The client needs a TLS backend; a build with `client` and neither fails to
compile.

## Your own HTTP client

With no features at all the crate is the request and response types plus
`sadad::wire`: each call's path, signed JSON body and response decoding,
under the same rules.  Nothing then depends on reqwest or tokio.

```toml
sadad = { version = "0.1", default-features = false }
```

```rust
use std::time::SystemTime;
use sadad::{PaymentRequest, Terminal, wire};

let call = wire::payment_request(&terminal, &req, SystemTime::now())?;
// POST call.body() as JSON to base URL + call.path(), read at most
// wire::MAX_RESPONSE_BYTES, then:
let token = call.decode(status, &response_body)?;
let page = wire::purchase_url(wire::DEFAULT_BASE_URL, &token);
```

## Supported Rust versions

The latest stable release and the two before it ("N-2").  `rust-version`
is currently 1.97, and is raised as new releases come out.

## API coverage

The purchase flow in Sadad's "راهنمای پیاده سازی فرآیند خرید درگاه پرداخت
اینترنتی" (purchase flow implementation guide), versions 1.10 and 1.11:
`PaymentRequest`, the `Purchase` page, the return post, and `Verify`.

Two optional fields of `PaymentRequest` are left out, because the guide
doesn't say how to build them: `SourcePanList`, whose blocks are encrypted
with the terminal key but whose time format isn't given, and
`NationalCodeEnc` (`PanAuthenticationType` 3), whose encryption isn't
described.

The guide types some answer fields as numbers and some as strings; the
client takes either.  `LocalDateTime` is sent in UTC, as RFC 3339 with
milliseconds, which is what Sadad has been seen accepting.  Refunds and
reversals are not in the guide; Sadad handles them in its merchant panel.

## Licence

Licensed under BSD-2-Clause (see `LICENSE`).
