// A query with no database and no offline entry fails the build.
fn main() {
    let _ = siderite::query!(db = "nowhere", "SELECT 1 AS one");
}
