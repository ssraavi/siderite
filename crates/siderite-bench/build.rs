//! Sets `cfg(siderite_native_sqlite)` for this package's targets.
//!
//! The `*_native` test targets are the SQLite suites of siderite-web and
//! siderite-migrations, compiled again here. With the cfg they also run
//! on `NativeSqliteBackend`: this package enables `sqlite-native`, which
//! those published crates cannot ask of siderite-backends.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(siderite_native_sqlite)");
    println!("cargo::rustc-cfg=siderite_native_sqlite");
}
