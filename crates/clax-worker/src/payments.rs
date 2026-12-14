//! Selling ClaxBot's credits on the Worker: the `CLAX_BOT_PAYMENTS` var
//! holds what the daemon's `[bot.payments]` table does, as JSON, and the
//! provider's key is the secret its `key_env` names. Off unless set. Only
//! a Stripe test-mode key is taken.

use clax_core::config::{BotPayments, PaymentsProvider, bot_payments_problem};

/// What `CLAX_BOT_PAYMENTS`'s value `var` says: the default (off) when
/// empty.
///
/// # Errors
/// Why it is refused: not a `[bot.payments]` table in JSON, a value
/// outside its range, or the in-process provider, which gives credits away
/// and is for a daemon in development.
pub fn config_of(var: &str) -> Result<BotPayments, String> {
    if var.trim().is_empty() {
        return Ok(BotPayments::default());
    }
    let p: BotPayments = serde_json::from_str(var).map_err(|e| e.to_string())?;
    if let Some((_, why)) = bot_payments_problem(&p) {
        return Err(why);
    }
    if p.provider == PaymentsProvider::Fake {
        return Err("a Worker does not take the provider \"fake\"".into());
    }
    Ok(p)
}

/// `CLAX_TEST_STRIPE_BASE`'s value as a stand-in for Stripe, which only a
/// Worker with the test routes takes, and only on loopback.
pub fn test_base(base: &str, test_routes: bool) -> Option<String> {
    let base = base.trim_end_matches('/');
    let port = base.strip_prefix("http://127.0.0.1:")?;
    (test_routes && port.parse::<u16>().is_ok()).then(|| base.to_string())
}

#[cfg(target_arch = "wasm32")]
mod js {
    use clax_http::payments::{HttpReply, HttpRequest, HttpSend, request_id};
    use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

    /// [`HttpSend`] over the Worker's `fetch`, redirects not followed. A
    /// provider that does not answer ends with the platform's own limit on
    /// a subrequest.
    #[derive(Clone, Copy, Default)]
    pub struct FetchSend;

    async fn send(req: HttpRequest) -> worker::Result<HttpReply> {
        let headers = Headers::new();
        for (k, v) in &req.headers {
            headers.set(k, v)?;
        }
        let mut init = RequestInit::new();
        init.with_method(Method::from(req.method.to_string()))
            .with_redirect(RequestRedirect::Manual);
        if let Some(form) = req.form {
            headers.set("content-type", "application/x-www-form-urlencoded")?;
            init.with_body(Some(form.into()));
        }
        init.with_headers(headers);
        let req = Request::new_with_init(&req.url, &init)?;
        let mut res = Fetch::Request(req).send().await?;
        let id = res.headers().get("request-id")?;
        Ok(HttpReply {
            status: res.status_code(),
            request_id: request_id(id.as_deref()),
            body: res.text().await?,
        })
    }

    #[async_trait::async_trait(?Send)]
    impl HttpSend for FetchSend {
        async fn send(&self, req: HttpRequest) -> Result<HttpReply, String> {
            send(req).await.map_err(|e| e.to_string())
        }
    }
}

/// The provider `p` names, its key read through `secret`, at `base` in a
/// test (else Stripe's own): none where it is off, or where the key is
/// missing or not a test-mode key (logged, without the key).
#[cfg(target_arch = "wasm32")]
pub fn provider(
    p: &BotPayments,
    secret: impl Fn(&str) -> String,
    base: Option<String>,
) -> Option<clax_http::bot::Payments> {
    use clax_http::payments::{STRIPE_API_BASE, Stripe};
    if p.provider != PaymentsProvider::StripeTest {
        return None;
    }
    let key = secret(&p.key_env).trim().to_string();
    let base = base.unwrap_or_else(|| STRIPE_API_BASE.to_string());
    match Stripe::test_mode_at(key, base, js::FetchSend) {
        Ok(s) => Some(std::sync::Arc::new(s)),
        Err(e) => {
            worker::console_warn!("ClaxBot sells no credits ({}): {e}", p.key_env);
            None
        }
    }
}

/// The Worker's `fetch` is wasm32's alone: a native build sells nothing.
#[cfg(not(target_arch = "wasm32"))]
pub fn provider(
    _: &BotPayments,
    _: impl Fn(&str) -> String,
    _: Option<String>,
) -> Option<clax_http::bot::Payments> {
    None
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_sells_nothing_unless_its_var_says_so() {
        assert_eq!(config_of("").unwrap(), BotPayments::default());
        assert_eq!(config_of(" ").unwrap().provider, PaymentsProvider::Off);
        assert_eq!(config_of("{}").unwrap().provider, PaymentsProvider::Off);
        let p = config_of(r#"{"provider":"stripe_test","pack_credits":5}"#).unwrap();
        assert_eq!(p.provider, PaymentsProvider::StripeTest);
        assert_eq!(p.pack_credits, 5);
        assert_eq!(p.currency, "usd");
    }

    #[test]
    fn a_bad_table_or_the_fake_provider_is_refused() {
        for v in [
            "stripe_test",
            r#"{"provider":"fake"}"#,
            r#"{"provider":"stripe"}"#,
            r#"{"provider":"stripe_test","pack_credits":0}"#,
            r#"{"provider":"stripe_test","key":"x"}"#,
        ] {
            assert!(config_of(v).is_err(), "{v}");
        }
    }

    #[test]
    fn only_a_test_worker_takes_a_loopback_stand_in_for_stripe() {
        let at = "http://127.0.0.1:4010";
        assert_eq!(test_base(at, true).as_deref(), Some(at));
        assert_eq!(test_base(at, false), None);
        for b in [
            "",
            "https://stripe.example",
            "http://127.0.0.1:x",
            "http://127.0.0.1:1@evil.example",
            "http://127.0.0.1.evil.example",
        ] {
            assert_eq!(test_base(b, true), None, "{b}");
        }
    }
}
