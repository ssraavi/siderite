// Unchecked queries still check placeholder arity at compile time.
fn main() {
    let _ = siderite::query_unchecked!("SELECT id FROM todos WHERE id = ?");
}
