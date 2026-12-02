// Copyright (c) 2026 Faraz Vahedi <kfv@FreeBSD.org>
//
// SPDX-License-Identifier: BSD-2-Clause

//! Verification (`Verify`).

/// A verified payment: Sadad's answer to a verify that settled it now or
/// before.
///
/// Every field but [`status`](Self::status) is as Sadad sent it, if it
/// did.  The guide lists them as the answer's outputs without saying
/// which a repeated verify (`ResCode` 100) carries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Verified {
    /// Settled by this verify, or by an earlier one.
    pub status: VerifyStatus,
    /// `Amount`, in rial.
    pub amount: Option<u64>,
    /// `OrderId`.
    pub order_id: Option<u64>,
    /// `RetrivalRefNo`: the reference number, which the merchant should
    /// keep and show the customer.
    pub retrieval_ref_no: Option<String>,
    /// `SystemTraceNo`: the trace number, which the merchant should keep
    /// and show the customer.
    pub system_trace_no: Option<String>,
    /// `TransactionDate`, as Sadad wrote it.
    pub transaction_date: Option<String>,
    /// `CardHolderFullName`.
    pub card_holder_name: Option<String>,
    /// `Description`, Sadad's text for the result.
    pub description: Option<String>,
}

impl Verified {
    /// Whether Sadad's answer names this order and amount.  `false` if
    /// either is missing from it.
    pub fn matches(&self, order_id: u64, amount: u64) -> bool {
        self.order_id == Some(order_id) && self.amount == Some(amount)
    }
}

/// Which of the two successful answers a verify got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerifyStatus {
    /// `ResCode` 0: this verify settled the payment.
    Verified,
    /// `ResCode` 100: the payment was verified before.
    AlreadyVerified,
}

int_enum! {
    /// `ResCode` from a verify, per section 7.2 of Sadad's guide.
    VerifyCode {
        /// `0`: verified.  The payment is settled.
        Verified = 0,
        /// `100`: verified before.  The payment is settled.
        AlreadyVerified = 100,
        /// `-1`: wrong parameters, or no such transaction.  Not to be
        /// repeated as it was.
        Invalid = -1,
        /// `101`: the time for verifying is over.  Not to be repeated.
        Expired = 101,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_needs_both() {
        let mut v = Verified {
            status: VerifyStatus::Verified,
            amount: Some(10),
            order_id: Some(1),
            retrieval_ref_no: None,
            system_trace_no: None,
            transaction_date: None,
            card_holder_name: None,
            description: None,
        };
        assert!(v.matches(1, 10));
        assert!(!v.matches(1, 11));
        assert!(!v.matches(2, 10));
        v.amount = None;
        assert!(!v.matches(1, 10));
    }
}
