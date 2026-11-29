// `dbs = []` requires at least one database alias.
fn main() {
    let _ = siderite::query!(dbs = [], "SELECT 1");
}
