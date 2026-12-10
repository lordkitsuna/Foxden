//! The outgoing webhooks (ADR 0061).

use jf_db::Database;
use jf_db::WebhookSettings;
use sqlx::PgPool;

fn settings(name: &str) -> WebhookSettings {
    WebhookSettings {
        name: name.to_owned(),
        url: "https://hooks.example/in".to_owned(),
        secret: "s3cret".to_owned(),
        event_types: vec!["ItemAdded".to_owned()],
        enabled: true,
    }
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn create_list_update_delete(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let webhooks = database.webhooks();
    let first = webhooks.create(&settings("chat")).await.expect("created");
    let second = webhooks.create(&settings("log")).await.expect("created");
    let names: Vec<String> = webhooks
        .list()
        .await
        .expect("listed")
        .into_iter()
        .map(|webhook| webhook.name)
        .collect();
    assert_eq!(names, ["chat", "log"], "oldest first");
    let mut changed = settings("chat");
    changed.enabled = false;
    changed.event_types = Vec::new();
    let updated = webhooks
        .update(first.id, &changed)
        .await
        .expect("updated")
        .expect("exists");
    assert!(!updated.enabled);
    assert!(updated.event_types.is_empty());
    assert_eq!(updated.created_at, first.created_at);
    assert_eq!(webhooks.get(first.id).await.expect("read"), Some(updated));
    assert!(webhooks.delete(second.id).await.expect("deleted"));
    assert!(!webhooks.delete(second.id).await.expect("deleted"), "gone");
    let unknown = uuid::Uuid::new_v4();
    assert_eq!(webhooks.update(unknown, &changed).await.expect("ran"), None);
}
