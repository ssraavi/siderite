use super::TestDb;
use chrono::NaiveTime;
use siderite_orm::Value;

#[tokio::test]
#[ignore = "requires explicit MYSQL_URL and an isolated live service"]
async fn time_cells_keep_clocks_and_preserve_durations() {
    let t = TestDb::open().await.unwrap();
    let sql = "SELECT CAST('01:02:03.000004' AS TIME(6)) AS clock, \
               CAST('-01:02:03.000004' AS TIME(6)) AS negative, \
               CAST('838:59:59' AS TIME) AS multi_day, \
               CAST(NULL AS TIME) AS missing, \
               CAST(CAST('-25:00:00' AS TIME) AS CHAR) AS duration_text";
    let result = t.db.raw_sql(sql, vec![]).await.unwrap();
    let row = &result.rows[0];
    let clock = NaiveTime::from_hms_micro_opt(1, 2, 3, 4).unwrap();
    assert_eq!(row.get("clock"), Some(&Value::Time(clock)));
    assert_eq!(
        row.get("negative"),
        Some(&Value::Text("-01:02:03.000004".into()))
    );
    assert_eq!(row.get("multi_day"), Some(&Value::Text("838:59:59".into())));
    assert_eq!(row.get("missing"), Some(&Value::Null));
    assert_eq!(row.get_as::<String>("duration_text").unwrap(), "-25:00:00");
    t.cleanup().await;
}
