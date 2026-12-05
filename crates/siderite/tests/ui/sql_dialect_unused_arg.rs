// Extra arguments in `sql!` that match no `:name` are rejected.
fn main() {
    let _ = siderite::sql!("SELECT 1", extra = 1_i64);
}
