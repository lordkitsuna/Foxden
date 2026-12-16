//! `BrowserApi`: the islands' client for the public API (ADR 0032): the
//! browser's `fetch` with the page's `Authorization` header, `foxden-model`
//! DTOs in and out. Paths are relative to `<base href>`. Compiled on the
//! server too (islands are), where it is never called.

use leptos::serde_json;
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen_futures::JsFuture;
use web_sys::Headers;
use web_sys::RequestInit;
use web_sys::Response;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

/// Why a call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserApiError {
    /// No answer (offline, aborted).
    Network(String),
    /// An error status.
    Status(u16),
    /// The answer was not the expected JSON.
    Decode(String),
}

/// Whether a request must outlive the page (a stop report on leaving).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Normal,
    KeepAlive,
}

/// The API as the page's user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct BrowserApi {
    /// The `Authorization` header (with the token).
    authorization: String,
}

impl BrowserApi {
    #[cfg(feature = "ssr")]
    pub fn new(authorization: String) -> Self {
        Self { authorization }
    }

    /// `POST path` with `body` as JSON, the answer ignored.
    pub async fn post_and_forget<B: Serialize>(
        &self,
        path: &str,
        body: &B,
        delivery: Delivery,
    ) -> Result<(), BrowserApiError> {
        let json = serde_json::to_string(body)
            .map_err(|error| BrowserApiError::Decode(error.to_string()))?;
        self.send("POST", path, Some(json), delivery).await?;
        Ok(())
    }

    /// `POST path` with `body` as JSON, the answer decoded.
    pub async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, BrowserApiError> {
        let json = serde_json::to_string(body)
            .map_err(|error| BrowserApiError::Decode(error.to_string()))?;
        let answer = self
            .send("POST", path, Some(json), Delivery::Normal)
            .await?;
        serde_json::from_str(&answer).map_err(|error| BrowserApiError::Decode(error.to_string()))
    }

    /// `GET path`, the answer decoded.
    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, BrowserApiError> {
        let answer = self.send("GET", path, None, Delivery::Normal).await?;
        serde_json::from_str(&answer).map_err(|error| BrowserApiError::Decode(error.to_string()))
    }

    /// `DELETE path`, the answer ignored.
    pub async fn delete(&self, path: &str, delivery: Delivery) -> Result<(), BrowserApiError> {
        self.send("DELETE", path, None, delivery).await?;
        Ok(())
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<String>,
        delivery: Delivery,
    ) -> Result<String, BrowserApiError> {
        let window =
            web_sys::window().ok_or_else(|| BrowserApiError::Network("no window".to_owned()))?;
        let headers = Headers::new().map_err(network)?;
        headers
            .set("Authorization", &self.authorization)
            .map_err(network)?;
        let init = RequestInit::new();
        init.set_method(method);
        if let Some(body) = body {
            headers
                .set("Content-Type", "application/json")
                .map_err(network)?;
            init.set_body(&JsValue::from_str(&body));
        }
        init.set_headers(&headers);
        if delivery == Delivery::KeepAlive {
            // `keepalive` has no web-sys setter.
            Reflect::set(&init, &JsValue::from_str("keepalive"), &JsValue::TRUE)
                .map_err(network)?;
        }
        let answer = JsFuture::from(window.fetch_with_str_and_init(path, &init))
            .await
            .map_err(network)?;
        let response: Response = answer.dyn_into().map_err(network)?;
        if !response.ok() {
            return Err(BrowserApiError::Status(response.status()));
        }
        let text = JsFuture::from(response.text().map_err(network)?)
            .await
            .map_err(network)?;
        Ok(text.as_string().unwrap_or_default())
    }
}

fn network(error: JsValue) -> BrowserApiError {
    BrowserApiError::Network(format!("{error:?}"))
}
