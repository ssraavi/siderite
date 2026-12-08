//! Live checks that one raw statement can target PostgreSQL or MySQL.
#![allow(clippy::unwrap_used)]

#[cfg(feature = "postgres-native")]
mod postgres {
    use siderite_backends::any::{AnyOptions, connect, connect_with};
    use siderite_orm::{OrmError, QueryError, Value, params};

    fn rewriting() -> AnyOptions {
        AnyOptions {
            rewrite_placeholders: true,
        }
    }

    fn url() -> String {
        let key = "DATABASE_URL";
        let url = std::env::var(key).unwrap_or_else(|_| panic!("{key}"));
        assert!(url.starts_with("postgres"), "DATABASE_URL must be postgres");
        url
    }

    #[tokio::test]
    #[ignore = "requires explicit DATABASE_URL and an isolated live service"]
    async fn question_marks_read_and_write() {
        let db = connect_with(&url(), rewriting()).await.unwrap();
        let rows = db
            .raw_sql("SELECT ?::int AS n, ?::text AS t", params![7_i64, "ann"])
            .await
            .unwrap();
        let row = &rows.rows[0];
        assert_eq!(row.get("n"), Some(&Value::Int(7)));
        assert_eq!(row.get("t"), Some(&Value::Text("ann".into())));
        db.transaction(|tx| async move {
            let create = concat!(
                "CREATE TEMP TABLE ph_items ",
                "(id INT PRIMARY KEY, name TEXT)",
            );
            tx.execute_script(create).await?;
            let insert = "INSERT INTO ph_items VALUES (?, ?)";
            tx.raw_execute(insert, params![1_i64, "ann"]).await?;
            let select = "SELECT name FROM ph_items WHERE id = ?";
            let got = tx.raw_sql(select, params![1_i64]).await?;
            let ann = Value::Text("ann".into());
            assert_eq!(got.rows[0].get("name"), Some(&ann));
            Ok::<(), siderite_orm::OrmError>(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires explicit DATABASE_URL and an isolated live service"]
    async fn strings_and_json_operators_keep_their_meaning() {
        let db = connect_with(&url(), rewriting()).await.unwrap();
        let literal = db.raw_sql("SELECT '?' AS t", vec![]).await.unwrap();
        assert_eq!(literal.rows[0].get("t"), Some(&Value::Text("?".into())));
        let any_key = db
            .raw_sql("SELECT '[\"a\"]'::jsonb ?| ARRAY['a'] AS ok", vec![])
            .await
            .unwrap();
        assert_eq!(any_key.rows[0].get("ok"), Some(&Value::Bool(true)));
        let bare = db
            .raw_sql("SELECT '{\"a\":1}'::jsonb ? 'a' AS ok", vec![])
            .await
            .unwrap_err();
        assert!(
            matches!(bare, OrmError::Query(QueryError::InvalidPlan(_))),
            "{bare}"
        );
        let mixed = db
            .raw_sql(
                "SELECT $1::jsonb ? 'a' AS ok",
                params![serde_json::json!({"a": 1})],
            )
            .await
            .unwrap();
        assert_eq!(mixed.rows[0].get("ok"), Some(&Value::Bool(true)));

        let plain = connect(&url()).await.unwrap();
        let operator = plain
            .raw_sql("SELECT '{\"a\":1}'::jsonb ? 'a' AS ok", vec![])
            .await
            .unwrap();
        assert_eq!(operator.rows[0].get("ok"), Some(&Value::Bool(true)));
    }
}

#[cfg(feature = "mysql-native")]
mod mysql {
    use siderite_backends::any::{AnyOptions, connect, connect_with};
    use siderite_orm::{Value, params};

    type Db = siderite_orm::Db;
    type Out = Result<(), siderite_orm::OrmError>;

    fn rewriting() -> AnyOptions {
        AnyOptions {
            rewrite_placeholders: true,
        }
    }

    fn url() -> String {
        let url = ["MYSQL_URL", "DATABASE_URL"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok())
            .unwrap_or_else(|| panic!("MYSQL_URL"));
        assert!(url.starts_with("mysql"), "MySQL URL required");
        url
    }

    #[tokio::test]
    #[ignore = "requires explicit MYSQL_URL and an isolated live service"]
    async fn dollar_placeholders_run_only_when_rewriting() {
        let db = connect_with(&url(), rewriting()).await.unwrap();
        let name = format!("ph_{}", uuid::Uuid::new_v4().simple());
        db.execute_script(&format!(
            "CREATE TABLE {name} (id INT PRIMARY KEY, name TEXT NOT NULL)"
        ))
        .await
        .unwrap();
        let outcome = exercise(&db, &name).await;
        db.execute_script(&format!("DROP TABLE IF EXISTS {name}"))
            .await
            .unwrap();
        outcome.unwrap();
    }

    async fn exercise(db: &Db, name: &str) -> Out {
        let insert = format!("INSERT INTO {name} (id, name) VALUES ($1, $2)");
        db.raw_execute(&insert, params![1_i64, "ann"]).await?;
        let select = format!("SELECT name FROM {name} WHERE id = $1");
        let rows = db.raw_sql(&select, params![1_i64]).await?;
        let ann = Value::Text("ann".into());
        assert_eq!(rows.rows[0].get("name"), Some(&ann));
        let qmark = format!("SELECT name FROM {name} WHERE id = ?");
        let again = db.raw_sql(&qmark, params![1_i64]).await?;
        assert_eq!(again.rows.len(), 1);
        let plain = connect(&url()).await.unwrap();
        let rejected = plain.raw_sql(&select, params![1_i64]).await;
        assert!(rejected.is_err(), "mysql must reject $1");
        let kept = plain.raw_sql(&qmark, params![1_i64]).await?;
        assert_eq!(kept.rows.len(), 1);
        Ok(())
    }
}
