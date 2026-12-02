// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

//! The payment request (`PaymentRequest`) and the token it returns.

use std::fmt;

/// A payment request, as [`Client::payment_request`] sends it.
///
/// Make one with [`PaymentRequest::new`], then set what else applies.
///
/// [`Client::payment_request`]: crate::Client::payment_request
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PaymentRequest {
    /// `OrderId`: the merchant's number for this payment.  It must not
    /// have been used on the terminal before.
    pub order_id: u64,
    /// `Amount`, in rial.
    pub amount: u64,
    /// `ReturnUrl`: where Sadad sends the customer's browser afterwards,
    /// with a POST that [`Callback`](crate::Callback) reads.
    pub return_url: String,
    /// `AdditionalData`: letters and digits only.
    pub additional_data: Option<String>,
    /// `MultiplexingData`: how the amount is split between the
    /// merchant's accounts.  Required on a terminal set up for splitting.
    pub multiplexing: Option<Multiplexing>,
    /// `UserId`: the cardholder's mobile number, for Sadad's service that
    /// saves and shows cards on the payment page.  Sadad enables that
    /// service per terminal, on the merchant's request.
    pub user_id: Option<u64>,
    /// `ApplicationName`: the requesting application, for Sadad's
    /// reports.
    pub application_name: Option<String>,
    /// `PanAuthenticationType`, with `NationalCode` or
    /// `CardHolderIdentity`: whose card the customer may pay with.
    pub card_holder: Option<CardHolderCheck>,
}

impl PaymentRequest {
    /// A request for `amount` rial under `order_id`, returning to
    /// `return_url`.
    pub fn new(
        order_id: u64,
        amount: u64,
        return_url: impl Into<String>,
    ) -> Self {
        PaymentRequest {
            order_id,
            amount,
            return_url: return_url.into(),
            additional_data: None,
            multiplexing: None,
            user_id: None,
            application_name: None,
            card_holder: None,
        }
    }
}

/// Splitting a payment between the merchant's accounts
/// (`MultiplexingData`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Multiplexing {
    /// `Type`: whether the shares are amounts or percentages.
    pub split: Split,
    /// `MultiplexingRows`: one share per account.
    pub shares: Vec<Share>,
}

impl Multiplexing {
    /// A split of this kind into these shares.
    pub fn new(split: Split, shares: Vec<Share>) -> Self {
        Multiplexing { split, shares }
    }

    /// The whole amount to one account: how a terminal set up for
    /// splitting takes a payment that isn't split.
    pub fn whole(account: Account, amount: u64) -> Self {
        Multiplexing::new(Split::Amount, vec![Share::new(account, amount)])
    }
}

/// How shares are given (`Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Split {
    /// `Amount`: each share in rial.  They must add up to the payment's
    /// amount.
    Amount,
    /// `Percentage`: each share in percent.
    Percentage,
}

impl Split {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Split::Amount => "Amount",
            Split::Percentage => "Percentage",
        }
    }
}

/// One account's share (a `MultiplexingRows` entry).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Share {
    /// `IbanNumber`: the account.
    pub account: Account,
    /// `Value`: rial or percent, as [`Multiplexing::split`] says.
    pub value: u64,
}

impl Share {
    /// `value` to `account`.
    pub fn new(account: Account, value: u64) -> Self {
        Share { account, value }
    }
}

/// An account in a split (`IbanNumber`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Account {
    /// The account's row among those set up for the terminal.
    Row(u32),
    /// The account's IBAN (Sheba) in full, with its `IR`.
    Iban(String),
}

/// Restricts payment to the customer's own card
/// (`PanAuthenticationType`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CardHolderCheck {
    /// Type 1: the card must belong to this national code (`NationalCode`,
    /// ten digits).
    NationalCode(String),
    /// Type 2: the card must belong to this mobile number
    /// (`CardHolderIdentity`).
    Mobile(String),
}

/// The token Sadad issues for a payment request.  It opens the payment
/// page, and verifies the payment afterwards.  Sadad gives it a short
/// life: send the customer on at once.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Token(String);

impl Token {
    /// A token as stored earlier, e.g. to verify a payment.
    pub fn new(token: impl Into<String>) -> Self {
        Token(token.into())
    }

    /// The token.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Token").field(&self.0).finish()
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

int_enum! {
    /// `ResCode` from a payment request, per section 7.1 of Sadad's guide.
    /// Anything but `Success` is a refusal.
    RequestCode {
        /// `0`: accepted; the answer carries a token.
        Success = 0,
        /// `3`: invalid merchant.
        InvalidMerchant = 3,
        /// `23`: inactive merchant.
        InactiveMerchant = 23,
        /// `58`: the terminal may not make this transaction.
        NotPermittedOnTerminal = 58,
        /// `61`: the amount is over the allowed limit.
        AmountOverLimit = 61,
        /// `1000`: the parameters are in the wrong order.
        ParameterOrder = 1000,
        /// `1001`: wrong payment parameters.
        BadParameters = 1001,
        /// `1002`: system error; the transaction failed.
        SystemError = 1002,
        /// `1003`: the merchant's IP address is wrong.
        WrongIp = 1003,
        /// `1004`: the merchant number is wrong.
        WrongMerchantNumber = 1004,
        /// `1005`: access error; try again later.
        AccessError = 1005,
        /// `1006`: system error.
        GatewayError = 1006,
        /// `1011`: repeated request: the order id was used before.
        DuplicateOrder = 1011,
        /// `1012`: wrong merchant details: date, time or terminal key.
        WrongMerchantDetails = 1012,
        /// `1015`: unknown error from the switch.
        SwitchError = 1015,
        /// `1017`: the amount is over the merchant's limit.
        AmountOverMerchantLimit = 1017,
        /// `1018`: date or time is off; synchronise the server's clock.
        ClockSkew = 1018,
        /// `1019`: Shetab payment is not available to this merchant.
        ShetabNotAvailable = 1019,
        /// `1020`: the merchant is deactivated.
        MerchantDeactivated = 1020,
        /// `1023`: invalid return URL.
        InvalidReturnUrl = 1023,
        /// `1024`: invalid merchant timestamp.
        InvalidTimestamp = 1024,
        /// `1025`: invalid signature.
        InvalidSignature = 1025,
        /// `1026`: invalid order id.
        InvalidOrderId = 1026,
        /// `1027`: invalid merchant number.
        InvalidMerchantNumber = 1027,
        /// `1028`: invalid terminal number.
        InvalidTerminalNumber = 1028,
        /// `1029`: the IP address is not among those the merchant
        /// declared.
        IpNotDeclared = 1029,
        /// `1030`: the domain is not among those the merchant declared.
        DomainNotDeclared = 1030,
        /// `1031`: the time allowed for payment is over.
        PaymentTimeOver = 1031,
        /// `1032`: this card may not pay this merchant.
        CardNotAllowed = 1032,
        /// `1033`: payments to this merchant are disabled after a problem
        /// at its site.
        MerchantSiteDisabled = 1033,
        /// `1036`: additional data missing or malformed.
        BadAdditionalData = 1036,
        /// `1037`: wrong merchant or terminal number.
        WrongMerchantOrTerminal = 1037,
        /// `1040`: the identifier given is not valid.
        InvalidIdentifier = 1040,
        /// `1053`: the request did not come from the merchant.
        NotFromMerchant = 1053,
        /// `1055`: invalid value in the input.
        InvalidInput = 1055,
        /// `1056`: the system is down for now; try again later.
        TemporarilyDown = 1056,
        /// `1058`: the payment service is out of service; try again later.
        OutOfService = 1058,
        /// `1061`: failed to make a unique code.
        UniqueCodeFailed = 1061,
        /// `1064`: try again.
        TryAgain = 1064,
        /// `1065`: the connection failed; try again shortly.
        ConnectionFailed = 1065,
        /// `1066`: the payment service is disabled for now.
        TemporarilyDisabled = 1066,
        /// `1068`: the system is down for an update.
        Updating = 1068,
        /// `1072`: error processing the merchant's optional parameters.
        OptionalParameters = 1072,
        /// `1101`: invalid amount.
        InvalidAmount = 1101,
        /// `1103`: invalid token.
        InvalidToken = 1103,
        /// `1104`: the split is wrong.
        BadMultiplexing = 1104,
        /// `1105`: the transaction was reversed; its time ran out.
        Reversed = 1105,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shows_itself() {
        let t = Token::new("abc");
        assert_eq!(t.to_string(), "abc");
        assert_eq!(format!("{t:?}"), "Token(\"abc\")");
    }

    #[test]
    fn whole_is_one_amount_share() {
        let m = Multiplexing::whole(Account::Row(1), 500);
        assert_eq!(m.split, Split::Amount);
        assert_eq!(m.shares, vec![Share::new(Account::Row(1), 500)]);
    }
}
