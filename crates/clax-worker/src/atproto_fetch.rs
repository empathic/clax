//! The transport Bluesky sign-in ([`clax_http::atproto`]) reaches the
//! network through on the Worker: the global `fetch` with
//! `redirect: "manual"`, so a 3xx comes back as itself (its body dropped
//! unread) and no request ever follows it to another host, and the body
//! read as a stream, cancelled once it passes the caller's cap, so an
//! answer of any size is never held whole. Natively (the Worker crate's
//! own tests) it is [`clax_http::atproto::default_fetch`].
//!
//! With `CLAX_TEST_ROUTES` = `1` the Worker answers `POST` [`TEST_PATH`]
//! by sending one request through this transport (`test_route`), for
//! `test-wasm.mjs`: the transport alone, without the resolver's guard.

use clax_http::atproto::Fetch;
use std::sync::Arc;

/// The Worker's transport for AT Protocol sign-in (see the module docs).
#[must_use]
pub(crate) fn fetch() -> Arc<dyn Fetch> {
    #[cfg(target_arch = "wasm32")]
    {
        Arc::new(wasm::WorkerFetch)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        clax_http::atproto::default_fetch()
    }
}

/// The transport's test route (see the module docs).
#[cfg(target_arch = "wasm32")]
pub(crate) const TEST_PATH: &str = "/_worker/atproto-fetch";

/// Sends the request the JSON body describes (`{"url", "max_body",
/// "headers"?: {name: value}, "body"?}`, a `POST` when it has a `body`)
/// through [`fetch`], and answers `{"status", "headers", "body"}`, or
/// `{"error"}` with the [`clax_http::atproto::FetchError`]'s name and
/// text. Only behind `CLAX_TEST_ROUTES`: it reaches any URL.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn test_route(mut req: worker::Request) -> worker::Result<worker::Response> {
    use clax_http::atproto::{Method, Request};
    use serde_json::{Value, json};
    let ask: Value = req.json().await?;
    let body = ask["body"].as_str().map(|b| b.as_bytes().to_vec());
    let sent = Request {
        method: if body.is_some() {
            Method::Post
        } else {
            Method::Get
        },
        url: worker::Url::parse(ask["url"].as_str().unwrap_or_default())?,
        headers: ask["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect(),
        body,
    };
    let max = ask["max_body"].as_u64().unwrap_or_default() as usize;
    let answer = match fetch().fetch(sent, max).await {
        Ok(r) => json!({
            "status": r.status,
            "headers": r.headers.into_iter().collect::<std::collections::BTreeMap<_, _>>(),
            "body": String::from_utf8_lossy(&r.body),
        }),
        Err(e) => json!({"error": format!("{e:?}")}),
    };
    worker::Response::from_json(&answer)
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use clax_http::atproto::{Fetch, FetchError, Method, Request, Response, USER_AGENT};
    use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    /// The global `fetch`, unfollowed redirects and a capped body.
    pub(super) struct WorkerFetch;

    fn get(o: &JsValue, key: &str) -> JsValue {
        Reflect::get(o, &key.into()).unwrap_or(JsValue::UNDEFINED)
    }

    fn message(e: &JsValue) -> String {
        e.dyn_ref::<js_sys::Error>()
            .map(|e| String::from(e.message()))
            .or_else(|| e.as_string())
            .unwrap_or_else(|| format!("{e:?}"))
    }

    fn upstream(e: JsValue) -> FetchError {
        FetchError::Upstream(message(&e))
    }

    /// `o[method](...args)`, awaited.
    async fn call(o: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let f: Function = get(o, method)
            .dyn_into()
            .map_err(|_| JsValue::from_str(&format!("no {method}()")))?;
        let argv: Array = args.iter().collect();
        let v = Reflect::apply(&f, o, &argv)?;
        JsFuture::from(Promise::resolve(&v)).await
    }

    /// Cancels the body of `res`, unread.
    async fn discard(res: &JsValue) {
        let body = get(res, "body");
        if body.is_object() {
            let _ = call(&body, "cancel", &[]).await;
        }
    }

    /// Every header of `res`, names lowercase (as `Headers` gives them).
    fn headers_of(res: &JsValue) -> Vec<(String, String)> {
        let h = get(res, "headers");
        let Ok(entries) = get(&h, "entries")
            .dyn_into::<Function>()
            .and_then(|f| f.call0(&h))
        else {
            return Vec::new();
        };
        let Ok(Some(iter)) = js_sys::try_iter(&entries) else {
            return Vec::new();
        };
        iter.filter_map(Result::ok)
            .filter_map(|pair| {
                let pair: Array = pair.dyn_into().ok()?;
                Some((pair.get(0).as_string()?, pair.get(1).as_string()?))
            })
            .collect()
    }

    /// The body of `res`, or [`FetchError::TooLarge`] once it passes `max`
    /// bytes (the stream cancelled there).
    async fn read_capped(res: &JsValue, max: usize) -> Result<Vec<u8>, FetchError> {
        let stream = get(res, "body");
        if !stream.is_object() {
            return Ok(Vec::new());
        }
        let reader = call(&stream, "getReader", &[]).await.map_err(upstream)?;
        let mut body = Vec::new();
        loop {
            let step = call(&reader, "read", &[]).await.map_err(upstream)?;
            if get(&step, "done").as_bool().unwrap_or(false) {
                return Ok(body);
            }
            let chunk = Uint8Array::new(&get(&step, "value"));
            let len = chunk.length() as usize;
            if body.len() + len > max {
                let _ = call(&reader, "cancel", &[]).await;
                return Err(FetchError::TooLarge);
            }
            let at = body.len();
            body.resize(at + len, 0);
            chunk.copy_to(&mut body[at..]);
        }
    }

    #[async_trait::async_trait(?Send)]
    impl Fetch for WorkerFetch {
        async fn fetch(&self, req: Request, max_body: usize) -> Result<Response, FetchError> {
            let headers = Object::new();
            for (k, v) in &req.headers {
                let _ = Reflect::set(&headers, &k.as_str().into(), &v.as_str().into());
            }
            if !req.headers.iter().any(|(k, _)| k == "user-agent") {
                let _ = Reflect::set(&headers, &"user-agent".into(), &USER_AGENT.into());
            }
            let init = Object::new();
            let method = match req.method {
                Method::Get => "GET",
                Method::Post => "POST",
            };
            let _ = Reflect::set(&init, &"method".into(), &method.into());
            let _ = Reflect::set(&init, &"redirect".into(), &"manual".into());
            let _ = Reflect::set(&init, &"headers".into(), &headers.into());
            if let Some(b) = &req.body {
                let _ = Reflect::set(
                    &init,
                    &"body".into(),
                    &Uint8Array::from(b.as_slice()).into(),
                );
            }
            let global = js_sys::global();
            let fetch: Function = get(&global, "fetch")
                .dyn_into()
                .map_err(|_| FetchError::Upstream("this Worker has no fetch".into()))?;
            let started = Reflect::apply(
                &fetch,
                &global,
                &Array::of2(&req.url.as_str().into(), &init.into()),
            )
            .map_err(upstream)?;
            let res = JsFuture::from(Promise::resolve(&started))
                .await
                .map_err(upstream)?;
            let status = get(&res, "status").as_f64().unwrap_or(0.0) as u16;
            let headers = headers_of(&res);
            let length = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, v)| v.trim().parse::<u64>().ok());
            if (300..400).contains(&status) {
                // Not followed: the caller refuses a redirect.
                discard(&res).await;
                return Ok(Response {
                    status,
                    headers,
                    body: Vec::new(),
                });
            }
            if length.is_some_and(|n| n > max_body as u64) {
                discard(&res).await;
                return Err(FetchError::TooLarge);
            }
            let body = read_capped(&res, max_body).await?;
            Ok(Response {
                status,
                headers,
                body,
            })
        }
    }
}
