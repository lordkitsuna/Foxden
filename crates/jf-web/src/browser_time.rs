//! The browser's clock and timers, for the islands. Compiled on the
//! server too (islands are), where nothing calls them.

use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::Date;
use web_sys::js_sys::Promise;

use crate::utc_time::UtcTime;

/// Now, on the browser's clock.
pub fn now() -> UtcTime {
    UtcTime(Date::now())
}

/// Waits `milliseconds`.
pub async fn sleep(milliseconds: i32) {
    let promise = Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            drop(
                window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds),
            );
        }
    });
    drop(JsFuture::from(promise).await);
}

/// Waits until `moment` on the browser's clock (at once if it passed).
pub async fn sleep_until(moment: UtcTime) {
    let wait = (moment - now()).max(0.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a wait of seconds in milliseconds"
    )]
    sleep(wait.round() as i32).await;
}
