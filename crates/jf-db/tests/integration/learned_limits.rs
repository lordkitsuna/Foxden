//! What devices learned from failed bolder decisions (ADR 0019).

use jf_db::Database;
use sqlx::PgPool;

fn limit(layer: &str, characteristic: &str) -> (String, String) {
    (layer.to_owned(), characteristic.to_owned())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn learn_list_reset(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let limits = database.learned_limits();
    limits.learn("tv", &[], "s0").await.expect("nothing");
    let truehd = limit("CompatibleAudioTrack", "mkv:truehd>ac3");
    let dts = limit("CompatibleAudioTrack", "mkv:dts>ac3");
    limits
        .learn("tv", &[truehd.clone(), dts.clone()], "s1")
        .await
        .expect("learned");
    limits
        .learn("phone", std::slice::from_ref(&truehd), "s2")
        .await
        .expect("learned");
    limits
        .learn("tv", std::slice::from_ref(&truehd), "s3")
        .await
        .expect("renewed");
    let tv = limits.list(Some("tv")).await.expect("listed");
    assert_eq!(tv.len(), 2, "one row per layer and characteristic");
    assert_eq!(
        (
            tv[0].characteristic.as_str(),
            tv[0].play_session_id.as_str()
        ),
        ("mkv:truehd>ac3", "s3"),
        "renewed"
    );
    assert_eq!(limits.list(None).await.expect("listed").len(), 3);
    assert_eq!(
        limits
            .reset("tv", Some("CompatibleAudioTrack"), Some("mkv:dts>ac3"))
            .await
            .expect("reset"),
        1
    );
    assert_eq!(
        limits
            .reset("tv", Some("Other"), None)
            .await
            .expect("reset"),
        0
    );
    assert_eq!(limits.reset("tv", None, None).await.expect("reset"), 1);
    let left = limits.list(None).await.expect("listed");
    assert_eq!(
        left.iter()
            .map(|row| row.device_id.as_str())
            .collect::<Vec<_>>(),
        ["phone"]
    );
}
