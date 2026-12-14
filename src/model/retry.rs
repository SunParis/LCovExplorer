//! One retry counter per model call, shared by transport and output checks.

use super::Model;
use anyhow::{Error, Result};
use serde_json::Value;
use std::borrow::Cow;
use std::fmt;
use std::time::Duration;

/// Error context attached when a model call uses its last allowed attempt.
///
/// Callers can use `error.downcast_ref::<RetryExhausted>()` to check the
/// retry outcome while retaining access to the underlying failure.
#[derive(Debug)]
pub struct RetryExhausted {
    /// Stage from the request context, or `model` for unlabelled requests.
    pub stage: String,
    /// Additional attempts allowed after the initial request.
    pub limit: usize,
}

impl fmt::Display for RetryExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} call failed on attempt {}: retry limit {} exhausted",
            self.stage,
            self.limit.saturating_add(1),
            self.limit
        )
    }
}

#[derive(Debug)]
struct RetryAfter(u64);

impl fmt::Display for RetryAfter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Retry-After {}s", self.0)
    }
}

pub(super) fn http_error(error: reqwest::Error, delay: Option<u64>) -> Error {
    let error = Error::new(error.without_url());
    match delay {
        Some(seconds) => error.context(RetryAfter(seconds)),
        None => error,
    }
}

fn retry_delay(error: &Error, retries: usize) -> Option<Duration> {
    let Some(http) = error.downcast_ref::<reqwest::Error>() else {
        // Invalid provider envelopes and missing text can be retried immediately.
        return Some(Duration::ZERO);
    };
    let transient = http.is_timeout()
        || http.is_connect()
        || http.is_body()
        || http.is_decode()
        || http.is_request() && !http.is_builder() && http.status().is_none()
        || http
            .status()
            .is_some_and(|status| matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504));
    if !transient {
        return None;
    }
    let delay = error
        .downcast_ref::<RetryAfter>()
        .map_or_else(|| (1u64 << retries.min(5)).min(30), |header| header.0);
    (delay <= 60).then(|| Duration::from_secs(delay))
}

type Feedback<'a> = dyn FnMut(&mut Value, &str, &str) -> Result<()> + 'a;

/// Returns the parsed stage result so validation never needs to run twice.
pub(crate) fn ask_checked<T>(
    model: &dyn Model,
    instructions: &str,
    context: &Value,
    validate: impl FnMut(&str, &Value) -> Result<T>,
    mut revise: impl FnMut(&mut Value, &str, &str) -> Result<()>,
) -> Result<T> {
    call(model, instructions, context, validate, Some(&mut revise))
}

pub(super) fn call<T>(
    model: &(impl Model + ?Sized),
    instructions: &str,
    data: &Value,
    mut validate: impl FnMut(&str, &Value) -> Result<T>,
    mut revise: Option<&mut Feedback<'_>>,
) -> Result<T> {
    let limit = model.max_retries();
    let stage = data["stage"].as_str().unwrap_or("model");
    let mut context = Cow::Borrowed(data);
    let mut last_rejection = None;
    let mut retries = 0;
    loop {
        let (error, delay, rejected) = match model.request_once(instructions, &context) {
            Ok(text) => match validate(&text, &context) {
                Ok(value) => return Ok(value),
                Err(error) => (error, Duration::ZERO, Some(text)),
            },
            Err(error) => {
                let Some(delay) = retry_delay(&error, retries) else {
                    return Err(error.context(format!("{stage} request failed")));
                };
                (error, delay, None)
            }
        };
        if retries == limit {
            return Err(error.context(RetryExhausted {
                stage: stage.to_owned(),
                limit,
            }));
        }
        if let (Some(reply), Some(revise)) = (rejected, revise.as_mut()) {
            let reason = format!("{error:#}");
            // A repeated domain diagnostic ends a correction with no progress.
            // Truncated or malformed JSON can recover on a fresh generation.
            let malformed = error
                .downcast_ref::<serde_json::Error>()
                .is_some_and(|e| e.is_syntax() || e.is_eof());
            if !malformed && last_rejection.as_ref() == Some(&reason) {
                return Err(error);
            }
            revise(context.to_mut(), &reply, &reason)?;
            last_rejection = Some(reason);
        }
        retries += 1;
        eprintln!(
            "{stage}: {error:#}, retry {retries}/{limit} in {}s",
            delay.as_secs()
        );
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
    }
}
