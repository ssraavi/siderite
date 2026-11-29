// A `query_as!` field must have the column's type.
struct Todo {
    id: String,
}

fn main() {
    let _ = siderite::query_as!(
        Todo,
        db = "sqlite_test",
        "SELECT id FROM todos WHERE id = ?",
        1_i64
    );
}
