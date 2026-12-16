//! The web client's forgot password pages (`/web/login/forgot-password`,
//! P23.5g2): a PIN file for the user name, then the PIN.

use serde_json::Value;
use sqlx::PgPool;

use crate::web_pages;

#[foxden_test_database::test]
async fn a_pin_resets_a_forgotten_password(pool: PgPool) {
    let f = web_pages::fixture(pool).await;
    let sign_in = web_pages::text(web_pages::send(&f, "GET", "/web/login", None, None).await).await;
    assert!(
        sign_in.contains("href=\"web/login/forgot-password\""),
        "{sign_in}"
    );
    let page =
        web_pages::text(web_pages::send(&f, "GET", "/web/login/forgot-password", None, None).await)
            .await;
    assert!(page.contains("name=\"username\""), "{page}");

    let answer = web_pages::text(
        web_pages::send(
            &f,
            "POST",
            "/web/login/forgot-password",
            None,
            Some("username=erin"),
        )
        .await,
    )
    .await;
    assert!(
        answer.contains("href=\"web/login/forgot-password/pin\""),
        "a local request gets a PIN file: {answer}"
    );
    let pin_file = answer
        .split("<code>")
        .nth(1)
        .and_then(|rest| rest.split("</code>").next())
        .expect("the PIN file's path")
        .to_owned();
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(&pin_file).expect("the PIN file"))
            .expect("JSON");
    let pin = stored["Pin"].as_str().expect("a PIN").replace('-', "");

    let wrong = web_pages::text(
        web_pages::send(
            &f,
            "POST",
            "/web/login/forgot-password/pin",
            None,
            Some("pin=00000000"),
        )
        .await,
    )
    .await;
    assert!(wrong.contains("class=\"error\""), "{wrong}");
    let reset = web_pages::text(
        web_pages::send(
            &f,
            "POST",
            "/web/login/forgot-password/pin",
            None,
            Some(&format!("pin={pin}")),
        )
        .await,
    )
    .await;
    assert!(reset.contains("<li>erin</li>"), "{reset}");

    let signed_in = web_pages::send(
        &f,
        "POST",
        "/web/login",
        None,
        Some(&format!("username=erin&password={pin}")),
    )
    .await;
    assert!(
        !web_pages::cookies(&signed_in, "/web").is_empty(),
        "the PIN is the password"
    );
}
