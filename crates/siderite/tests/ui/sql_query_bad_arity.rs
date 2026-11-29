// `#[siderite::sql_query]` rejects missing parameter declarations.
#[siderite::sql_query(
    db = "sqlite_test",
    "SELECT id FROM todos WHERE id = ?"
)]
struct Bad;

fn main() {}
