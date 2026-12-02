// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

//! Both calls on the wire, checked against a loopback server, plus
//! transport behaviour: limits, timeouts and headers.

use std::time::Duration;

use serde_json::{Value, json};

use sadad::{
    Client, Error, MAX_RESPONSE_BYTES, PaymentRequest, Terminal, Token,
    VerifyStatus,
};

mod common;

use common::{Captured, Reply, serve, serve_once};

// A test key, not a real one.
const KEY: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcY";

fn terminal() -> Terminal {
    Terminal::new("000000140336964", "24000000", KEY).unwrap()
}

fn client(base: &str) -> Client {
    Client::builder().base_url(base).build().unwrap()
}

fn json_body(got: &Captured) -> Value {
    assert_eq!(got.method, "POST");
    assert_eq!(got.header("content-type"), Some("application/json"));
    assert_eq!(got.header("accept"), Some("application/json"));
    serde_json::from_slice(&got.body).unwrap()
}

/// A base URL nothing listens on: a request that does go out fails as a
/// transport error.
fn dead_base() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    base
}

#[tokio::test]
async fn payment_request() {
    let (base, got) = serve_once(
        200,
        br#"{"ResCode":0,"Token":"0001B2C3","Description":"ok"}"#.to_vec(),
    )
    .await;
    let c = client(&base);
    let req = PaymentRequest::new(1, 10000, "https://shop.example/back");
    let token = c.payment_request(&terminal(), &req).await.unwrap();
    assert_eq!(token, Token::new("0001B2C3"));
    assert_eq!(
        c.purchase_url(&token),
        format!("{base}/Purchase?Token=0001B2C3")
    );

    let got = got.await.unwrap();
    assert_eq!(got.target, "/api/v0/Request/PaymentRequest");
    assert!(
        got.header("user-agent").unwrap().starts_with("sadad/"),
        "{:?}",
        got.header("user-agent")
    );
    let mut body = json_body(&got);
    let at = body
        .as_object_mut()
        .unwrap()
        .remove("LocalDateTime")
        .unwrap();
    let at = at.as_str().unwrap();
    assert!(at.len() == 24 && at.ends_with('Z'), "{at}");
    assert_eq!(
        body,
        json!({
            "MerchantId": "000000140336964",
            "TerminalId": "24000000",
            "Amount": 10000,
            "OrderId": 1,
            "ReturnUrl": "https://shop.example/back",
            "SignData": "Xm8PcIZ7jdfIlTnULQsdTY9Ftb4j8WxO",
        })
    );
}

#[tokio::test]
async fn payment_refusals() {
    let (base, _) = serve_once(
        200,
        r#"{"ResCode":1011,"Token":null,"Description":"تکراری"}"#
            .as_bytes()
            .to_vec(),
    )
    .await;
    let req = PaymentRequest::new(1, 10000, "https://shop.example/back");
    match client(&base).payment_request(&terminal(), &req).await {
        Err(Error::Api(e)) => {
            assert_eq!(e.res_code(), Some(1011));
            assert_eq!(
                sadad::RequestCode::from_code(1011),
                sadad::RequestCode::DuplicateOrder
            );
        }
        other => panic!("{other:?}"),
    }

    let (base, _) = serve_once(503, b"Service Unavailable".to_vec()).await;
    match client(&base).payment_request(&terminal(), &req).await {
        Err(Error::Api(e)) => assert_eq!((e.status, e.res_code), (503, None)),
        other => panic!("{other:?}"),
    }

    // Refused locally: nothing is sent.
    let mut bad = req.clone();
    bad.additional_data = Some("not ok".into());
    assert!(matches!(
        client(&dead_base())
            .payment_request(&terminal(), &bad)
            .await,
        Err(Error::InvalidArgument(_))
    ));
}

#[tokio::test]
async fn verify() {
    let (base, got) = serve_once(
        200,
        br#"{"ResCode":0,"Amount":10000,"Description":"ok",
             "RetrivalRefNo":"000123456789","SystemTraceNo":"654321",
             "OrderId":1,"TransactionDate":"2025/12/02 15:34:05",
             "CardHolderFullName":"x"}"#
            .to_vec(),
    )
    .await;
    let token = Token::new("abcdefgh");
    let v = client(&base).verify(&terminal(), &token).await.unwrap();
    assert_eq!(v.status, VerifyStatus::Verified);
    assert!(v.matches(1, 10000));
    assert_eq!(v.retrieval_ref_no.as_deref(), Some("000123456789"));
    assert_eq!(v.system_trace_no.as_deref(), Some("654321"));

    let got = got.await.unwrap();
    assert_eq!(got.target, "/api/v0/Advice/Verify");
    assert_eq!(
        json_body(&got),
        json!({"Token": "abcdefgh", "SignData": "RUYJf0XvWxqPRbW+I/FsTg=="})
    );

    let (base, _) = serve_once(200, br#"{"ResCode":100}"#.to_vec()).await;
    let v = client(&base).verify(&terminal(), &token).await.unwrap();
    assert_eq!(v.status, VerifyStatus::AlreadyVerified);

    let (base, _) = serve_once(200, br#"{"ResCode":101}"#.to_vec()).await;
    match client(&base).verify(&terminal(), &token).await {
        Err(Error::Api(e)) => assert_eq!(
            sadad::VerifyCode::from_code(e.res_code.unwrap()),
            sadad::VerifyCode::Expired
        ),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn large_responses_are_refused() {
    let mut big = br#"{"ResCode":0,"Token":""#.to_vec();
    big.resize(MAX_RESPONSE_BYTES + 1, b'x');
    let (base, _) = serve_once(200, big).await;
    assert!(matches!(
        client(&base).verify(&terminal(), &Token::new("t")).await,
        Err(Error::ResponseTooLarge)
    ));
}

#[tokio::test]
async fn transport_errors() {
    let (base, _) = serve(Reply::Hang).await;
    let c = Client::builder()
        .base_url(&base)
        .timeout(Duration::from_millis(200))
        .build()
        .unwrap();
    match c.verify(&terminal(), &Token::new("t")).await {
        Err(Error::Transport(e)) => assert!(e.is_timeout(), "{e:?}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        client(&dead_base())
            .verify(&terminal(), &Token::new("t"))
            .await,
        Err(Error::Transport(_))
    ));
}
