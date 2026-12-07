use super::*;
use siderite_orm::{BackendKind, IsolationLevel};

#[test]
fn key_prefix_is_prepended_and_empty_prefix_is_identity() {
    assert_eq!(prefixed_key("", "user:1"), "user:1");
    assert_eq!(prefixed_key("app:", "user:1"), "app:user:1");
    assert_eq!(prefixed_key("app:", ""), "app:");
    assert_eq!(prefixed_key("ns", "user"), "nsuser");
}

#[test]
fn glob_metacharacters_in_a_prefix_are_escaped() {
    assert_eq!(glob_literal("a*b?c[d]\\e"), "a\\*b\\?c\\[d]\\\\e");
    assert_eq!(glob_literal("plain:"), "plain:");
}

#[test]
fn ttl_bounds_are_rejected_before_any_connection() {
    assert!(matches!(
        required_ttl(Duration::ZERO),
        Err(RedisError::Invalid(_))
    ));
    assert!(matches!(
        optional_ttl(Some(Duration::from_nanos(1))),
        Err(RedisError::Invalid(_))
    ));
    assert_eq!(
        optional_ttl(Some(Duration::from_millis(1500))).unwrap(),
        Some(1500)
    );
    assert_eq!(optional_ttl(None).unwrap(), None);
    let too_long = Duration::from_millis(MAX_TTL_MS).saturating_add(Duration::from_millis(1));
    assert!(matches!(
        required_ttl(too_long),
        Err(RedisError::Invalid(_))
    ));
    let orm = OrmError::from(required_ttl(Duration::ZERO).unwrap_err());
    assert!(matches!(orm, OrmError::Query(QueryError::InvalidPlan(_))));
}

#[test]
fn relational_features_fail_before_any_connection() {
    assert!(matches!(
        RedisStore::require(Feature::RowLocking),
        Err(RedisError::Capability(
            BackendCapabilityError::RowLockingUnsupported {
                backend: BackendKind::Redis
            }
        ))
    ));
    let err = RedisStore::require(Feature::Joins).unwrap_err();
    assert!(matches!(
        OrmError::from(err),
        OrmError::Capability(BackendCapabilityError::Unsupported {
            backend: BackendKind::Redis,
            feature: Feature::Joins,
        })
    ));
    assert!(RedisStore::require(Feature::Savepoints).is_err());
    assert!(RedisStore::require(Feature::Isolation(IsolationLevel::Serializable)).is_err());
    assert!(!RedisStore::capabilities().supports(Feature::CaseInsensitiveLike));
}

#[test]
fn driver_and_decode_errors_map_into_orm_error() {
    let connection = RedisError::Connection("refused".into());
    assert!(matches!(
        OrmError::from(connection),
        OrmError::Backend(BackendError::Connection(message)) if message == "refused"
    ));
    let command = RedisError::Command("WRONGTYPE".into());
    assert!(matches!(
        OrmError::from(command),
        OrmError::Backend(BackendError::Database(message)) if message == "WRONGTYPE"
    ));
    let decode = RedisError::Decode {
        key: "widget".into(),
        reason: "invalid JSON".into(),
    };
    assert!(matches!(
        OrmError::from(decode),
        OrmError::Query(QueryError::Decode { column, reason })
            if column == "widget" && reason == "invalid JSON"
    ));
}

#[test]
fn store_type_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<RedisStore>();
}

#[tokio::test]
async fn a_malformed_url_is_a_connection_error() {
    let err = RedisStore::connect("not a url").await.unwrap_err();
    assert!(matches!(err, RedisError::Connection(_)));
    assert!(matches!(
        OrmError::from(err),
        OrmError::Backend(BackendError::Connection(_))
    ));
}
