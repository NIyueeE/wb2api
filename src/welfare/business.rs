//! Classification of claim-style business refusals.
//!
//! `WorkBuddy` reports ordinary one-time-claim states such as "already claimed"
//! and "campaign closed" as HTTP 400 with a JSON envelope. At the transport
//! layer they look like failures, but a later attempt can never change them.
//! The scheduler must not back off and retry them for the rest of the day, and
//! the panel must not present them as errors. Classifying them once keeps the
//! daily routines and the growth-task claim path consistent.

use serde_json::Value;

use crate::error::{Error, Result};

/// Message fragments that mean the reward was already granted.
const ALREADY: [&str; 5] = ["已领取", "已领过", "限领一次", "重复领取", "已兑换"];
/// Message fragments that mean the campaign can no longer grant a reward.
const UNAVAILABLE: [&str; 6] = ["已过期", "过期", "未开启", "已结束", "次数不足", "未开始"];

/// What a claim-style business answer means for the current cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BusinessOutcome {
    /// The upstream granted the reward.
    Success,
    /// The account had already received this one-time reward.
    Already,
    /// The campaign is closed, expired or otherwise unavailable for now.
    Unavailable,
    /// The request failed in a way a later cycle may still fix.
    Failed,
}

/// Classifies a business code and message.
pub(super) fn classify_code(code: i64, message: &str) -> BusinessOutcome {
    if code == 0 {
        return BusinessOutcome::Success;
    }
    if code != 10001 {
        return BusinessOutcome::Failed;
    }
    if ALREADY.iter().any(|hint| message.contains(hint)) {
        BusinessOutcome::Already
    } else if UNAVAILABLE.iter().any(|hint| message.contains(hint)) {
        BusinessOutcome::Unavailable
    } else {
        BusinessOutcome::Failed
    }
}

/// Classifies the answer to one claim-style POST.
///
/// Returns the outcome and the upstream's message (or the transport error).
pub(super) fn classify_result(result: &Result<Value>) -> (BusinessOutcome, String) {
    match result {
        Ok(payload) => {
            let code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
            let message = envelope_message(payload, "上游返回错误");
            (classify_code(code, &message), message)
        }
        Err(Error::Upstream {
            status: 400,
            detail,
        }) => {
            // One-time claims report routine business states as 400 + envelope.
            let (code, message) = parse_error_envelope(detail);
            (classify_code(code, &message), message)
        }
        Err(err) => (BusinessOutcome::Failed, err.to_string()),
    }
}

/// Reads a code and message from an HTTP error body.
pub(super) fn parse_error_envelope(detail: &str) -> (i64, String) {
    if let Ok(value) = serde_json::from_str::<Value>(detail) {
        let code = value
            .get("code")
            .and_then(|code| {
                code.as_i64()
                    .or_else(|| code.as_str().and_then(|text| text.trim().parse().ok()))
            })
            .unwrap_or(-1);
        let message = envelope_message(&value, detail);
        return (code, message);
    }
    (-1, detail.to_owned())
}

/// Reads the error message from a failed upstream envelope.
fn envelope_message(payload: &Value, fallback: &str) -> String {
    payload
        .get("msg")
        .or_else(|| payload.get("message"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_already_claimed_gift_is_terminal_not_a_failure() {
        let result = Err(Error::Upstream {
            status: 400,
            detail: serde_json::json!({
                "code": 10001,
                "msg": "每人限领一次，您已领取过无法重复领取"
            })
            .to_string(),
        });
        let (outcome, message) = classify_result(&result);
        assert_eq!(outcome, BusinessOutcome::Already);
        assert!(message.contains("已领取"));
    }

    #[test]
    fn a_closed_compensation_is_terminal_not_a_failure() {
        let result = Err(Error::Upstream {
            status: 400,
            detail: serde_json::json!({
                "code": 10001,
                "msg": "补偿领取活动未开启或已过期"
            })
            .to_string(),
        });
        assert_eq!(classify_result(&result).0, BusinessOutcome::Unavailable);
    }

    #[test]
    fn an_unclassified_business_refusal_still_fails() {
        let result = Err(Error::Upstream {
            status: 400,
            detail: serde_json::json!({
                "code": 10001,
                "msg": "请求参数错误"
            })
            .to_string(),
        });
        assert_eq!(classify_result(&result).0, BusinessOutcome::Failed);
        let server_error = Err(Error::Upstream {
            status: 500,
            detail: "temporarily unavailable".to_owned(),
        });
        assert_eq!(classify_result(&server_error).0, BusinessOutcome::Failed);
    }

    #[test]
    fn a_successful_claim_is_counted() {
        let result = Ok(serde_json::json!({
            "code": 0,
            "msg": "success",
            "data": {"credit": 50}
        }));
        assert_eq!(classify_result(&result).0, BusinessOutcome::Success);
    }
}
