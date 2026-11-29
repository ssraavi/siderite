// A query's arguments must match its placeholders.
fn main() {
    let _ = siderite::query!(
        db = "sqlite_test",
        "SELECT id FROM todos WHERE id = ?"
    );
}
