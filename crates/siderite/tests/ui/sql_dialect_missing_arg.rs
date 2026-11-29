// Every `:name` placeholder in `sql!` must be bound.
fn main() {
    let _ = siderite::sql!("SELECT * FROM t WHERE id = :id");
}
