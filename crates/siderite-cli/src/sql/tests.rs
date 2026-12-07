use super::*;
use std::collections::BTreeMap;

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn compare_names_every_difference() {
    let committed = map(&[("query-a.json", "1"), ("query-b.json", "2")]);
    let fresh = map(&[
        ("query-a.json", "1"),
        ("query-b.json", "3"),
        ("query-c.json", "4"),
    ]);
    assert_eq!(
        compare(&committed, &fresh),
        ["changed: query-b.json", "missing: query-c.json"]
    );
    let unused = compare(&committed, &map(&[("query-a.json", "1")]));
    assert_eq!(unused, ["unused: query-b.json"]);
    assert!(compare(&committed, &committed).is_empty());
}

#[test]
fn flags_and_forwarded_arguments() -> Result<(), CliError> {
    let run = |check, forwarded: &[&str]| Flags::Run {
        check,
        forwarded: forwarded.iter().map(|a| (*a).to_owned()).collect(),
    };
    assert_eq!(split_flags(&["--check"])?, run(true, &[]));
    assert_eq!(
        split_flags(&["--", "--features", "x"])?,
        run(false, &["--features", "x"])
    );
    assert_eq!(split_flags(&["--help"])?, Flags::Help);
    assert_eq!(split_flags(&["--check", "-h"])?, Flags::Help);
    assert_eq!(split_flags(&["--", "--help"])?, run(false, &["--help"]));
    assert!(split_flags(&["--bogus"]).is_err());
    Ok(())
}

#[tokio::test]
async fn verify_and_publish_preserve_integrity() -> Result<(), CliError> {
    let tmp = std::env::temp_dir();
    let root = tmp.join(format!("siderite-pub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let staging = root.join("staging");
    let cache = root.join("cache");
    std::fs::create_dir_all(&staging).map_err(io_error(&staging))?;
    std::fs::create_dir_all(&cache).map_err(io_error(&cache))?;

    let stale = cache.join("query-old.json");
    std::fs::write(&stale, "{}").map_err(io_error(&stale))?;

    let fp = staging.join("schema-unit.fingerprint");
    let good = staging.join("query-good.json");
    std::fs::write(&fp, "sha256:111\n").map_err(io_error(&fp))?;
    std::fs::write(
        &good,
        r#"{"alias":"unit","schema_fingerprint":"sha256:111"}"#,
    )
    .map_err(io_error(&good))?;
    let staged = entries_strict(&staging)?;
    check_cache(&staging, &staged)?;
    let pre_fps = read_fingerprints(&cache)?;
    publish(&staging, &cache, &staged, &pre_fps).await?;
    assert!(!stale.exists());
    assert!(cache.join("query-good.json").exists());
    assert!(cache.join("schema-unit.fingerprint").exists());

    let stale_fp = "schema-unit.fingerprint";
    let stale_pre = map(&[(stale_fp, "sha256:000\n")]);
    assert!(
        publish(&staging, &cache, &staged, &stale_pre)
            .await
            .is_err()
    );

    let bad = map(&[
        (
            "query-bad.json",
            r#"{"alias":"unit","schema_fingerprint":"sha256:222"}"#,
        ),
        ("schema-unit.fingerprint", "sha256:111\n"),
    ]);
    assert!(check_cache(&staging, &bad).is_err());

    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[tokio::test]
async fn sql_prepare_runs_inside_tokio_runtime() -> Result<(), CliError> {
    let tmp = std::env::temp_dir();
    let pid = std::process::id();
    let root = tmp.join(format!("siderite-prep-rt-{pid}"));
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).map_err(io_error(&src))?;
    let toml = root.join("Cargo.toml");
    std::fs::write(
        &toml,
        "[package]\nname = \"prep_smoke\"\nversion = \"0.1.0\"\n\
         edition = \"2024\"\n[workspace]\n",
    )
    .map_err(io_error(&toml))?;
    let lib = src.join("lib.rs");
    std::fs::write(&lib, "pub fn ok() {}\n").map_err(io_error(&lib))?;

    let isolated = root.join("isolated_cache");
    fn make_args(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_owned()).collect()
    }
    let proj = ProjectArgs::default();
    let prep_args = make_args(&["sql", "prepare"]);
    let code = run_at(&prep_args, &root, &proj, Some(&isolated)).await?;
    assert_eq!(code, 0);
    assert!(isolated.exists());
    let check_args = make_args(&["sql", "prepare", "--check"]);
    let fut = run_at(&check_args, &root, &proj, Some(&isolated));
    let code_chk = fut.await?;
    assert_eq!(code_chk, 0);

    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
