//! Playback decision records (ADR 0019).

use jf_db::Database;
use jf_db::DecisionFilter;
use jf_db::NewPlaybackDecision;
use sqlx::PgPool;
use uuid::Uuid;

async fn user(pool: &PgPool, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, $2, 'Default', 'Default')",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await
    .expect("user");
    id
}

fn decision(session: &str, user_id: Uuid, device: Option<&str>, item: u128) -> NewPlaybackDecision {
    NewPlaybackDecision {
        play_session_id: session.to_owned(),
        user_id,
        device_id: device.map(str::to_owned),
        item_id: Uuid::from_u128(item),
        media_source_id: format!("{item:032x}"),
        play_method: "Transcode".to_owned(),
        transcode_reasons: vec![
            "ContainerNotSupported".to_owned(),
            "AudioChannelsNotSupported".to_owned(),
        ],
        layers: vec!["StereoDownmix".to_owned()],
        bolder: vec!["CompatibleAudioTrack:mkv:truehd>ac3".to_owned()],
    }
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn record_list_and_prune(pool: PgPool) {
    let erin = user(&pool, "erin").await;
    let finn = user(&pool, "finn").await;
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let decisions = database.playback_decisions();
    decisions.record(&[]).await.expect("nothing");
    let first = decision("s1", erin, Some("phone"), 1);
    let second = decision("s2", erin, Some("tv"), 2);
    let third = decision("s3", finn, None, 1);
    decisions
        .record(&[first.clone(), second.clone()])
        .await
        .expect("recorded");
    decisions
        .record(std::slice::from_ref(&third))
        .await
        .expect("recorded");
    let all = decisions
        .list(&DecisionFilter::default(), 10)
        .await
        .expect("listed");
    let sessions: Vec<&str> = all
        .iter()
        .map(|row| row.decision.play_session_id.as_str())
        .collect();
    assert_eq!(sessions, ["s3", "s2", "s1"], "newest first");
    assert_eq!(all[2].decision, first, "stored as given");
    let filtered = |filter: DecisionFilter| async move {
        let rows = decisions.list(&filter, 10).await.expect("listed");
        rows.into_iter()
            .map(|row| row.decision.play_session_id)
            .collect::<Vec<_>>()
    };
    let by_user = DecisionFilter {
        user_id: Some(erin),
        ..DecisionFilter::default()
    };
    assert_eq!(filtered(by_user).await, ["s2", "s1"]);
    let by_device = DecisionFilter {
        device_id: Some("tv".to_owned()),
        ..DecisionFilter::default()
    };
    assert_eq!(filtered(by_device).await, ["s2"]);
    let by_item = DecisionFilter {
        item_id: Some(Uuid::from_u128(1)),
        ..DecisionFilter::default()
    };
    assert_eq!(filtered(by_item).await, ["s3", "s1"]);
    let by_session = DecisionFilter {
        play_session_id: Some("s1".to_owned()),
        ..DecisionFilter::default()
    };
    assert_eq!(filtered(by_session).await, ["s1"]);
    assert_eq!(
        decisions
            .list(&DecisionFilter::default(), 1)
            .await
            .expect("listed")
            .len(),
        1
    );
    sqlx::query("UPDATE playback_decisions SET decided_at = now() - interval '31 days' WHERE play_session_id = 's1'")
        .execute(&pool)
        .await
        .expect("aged");
    decisions
        .record(&[decision("s4", finn, None, 3)])
        .await
        .expect("recorded");
    let left = filtered(DecisionFilter::default()).await;
    assert_eq!(left, ["s4", "s3", "s2"], "older than 30 days dropped");
}
