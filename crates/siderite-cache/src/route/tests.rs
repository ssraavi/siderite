use super::codec::{decode, encode};
use super::policy::cache_control_forbids_store;
use http::{HeaderMap, HeaderName, HeaderValue};

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(
            HeaderName::try_from(*name).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
}

#[test]
fn cache_control_detects_no_store_no_cache_and_private() {
    assert!(cache_control_forbids_store(&headers(&[(
        "cache-control",
        "no-store"
    )])));
    assert!(cache_control_forbids_store(&headers(&[(
        "cache-control",
        "max-age=0, Private"
    )])));
    assert!(cache_control_forbids_store(&headers(&[(
        "cache-control",
        "public, no-store, max-age=60"
    )])));
    assert!(cache_control_forbids_store(&headers(&[
        ("cache-control", "max-age=60"),
        ("cache-control", "private=\"Set-Cookie\""),
    ])));
    assert!(!cache_control_forbids_store(&headers(&[(
        "cache-control",
        "public, max-age=60"
    )])));
    assert!(cache_control_forbids_store(&headers(&[(
        "cache-control",
        "No-Cache"
    )])));
    assert!(!cache_control_forbids_store(&HeaderMap::new()));
}

#[test]
fn encode_decode_roundtrip_strips_hop_by_hop() {
    let mut map = headers(&[
        ("content-type", "text/plain"),
        ("x-foo", "bar"),
        ("transfer-encoding", "chunked"),
        ("x-cache", "miss"),
    ]);
    map.append("x-foo", HeaderValue::from_static("baz"));
    let encoded = encode(&map, b"hello").unwrap();
    let (decoded, body) = decode(&encoded, 8192, 1024).unwrap();
    assert_eq!(body, b"hello");
    assert_eq!(
        decoded
            .get_all("x-foo")
            .iter()
            .map(|v| v.as_bytes())
            .collect::<Vec<_>>(),
        [b"bar".as_slice(), b"baz".as_slice()]
    );
    assert!(decoded.get("transfer-encoding").is_none());
    assert!(decoded.get("x-cache").is_none());
    assert_eq!(
        decoded.get("content-type").unwrap().as_bytes(),
        b"text/plain"
    );
}

#[test]
fn decode_rejects_garbage() {
    assert!(decode(b"not-json", 8192, 1024).is_none());
    assert!(decode(b"{}", 8192, 1024).is_none());
}
