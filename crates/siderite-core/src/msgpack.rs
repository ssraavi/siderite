//! MessagePack responses (feature `msgpack`).
//!
//! [`MsgPack`] and [`MsgPackDump`] are the binary counterparts of
//! [`Json`](crate::Json) and [`JsonDump`](crate::JsonDump): the value is
//! serialized through [`Dump`], so computed fields, serializers, serialization
//! aliases and [`DumpOptions`] apply exactly as they do for JSON. Structs
//! and maps are encoded as MessagePack maps keyed by name, never as
//! positional arrays, so the output matches the documented schema.

use crate::error::ApiError;
use crate::response::with_content_type;
use crate::response::{IntoResponse, Response, SUCCESS};
use siderite_openapi::{Operation, Schema, SchemaRegistry};
use siderite_validation::dump::DumpSerialize;
use siderite_validation::{Dump, DumpOptions};

/// The registered MessagePack media type.
pub const MSGPACK_CONTENT_TYPE: &str = "application/vnd.msgpack";

/// MessagePack response body, serialized through [`Dump`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MsgPack<T>(pub T);

/// MessagePack response serialized with explicit [`DumpOptions`].
#[derive(Debug, Clone)]
pub struct MsgPackDump<T>(pub T, pub DumpOptions);

/// Encode `value` with `opts` as MessagePack.
///
/// Args:
///     value: The value to serialize.
///     opts: Dump options to apply.
///
/// Returns:
///     The encoded bytes.
///
/// # Errors
/// Serialization failures of the value or its `Dump` implementation.
pub fn to_msgpack<T: Dump + ?Sized>(
    value: &T,
    opts: &DumpOptions,
) -> Result<Vec<u8>, rmp_serde::encode::Error> {
    rmp_serde::to_vec_named(&DumpSerialize(value, opts))
}

fn respond<T: Dump + ?Sized>(value: &T, opts: &DumpOptions) -> Response {
    match to_msgpack(value, opts) {
        Ok(bytes) => with_content_type(MSGPACK_CONTENT_TYPE, bytes),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

/// Document a MessagePack success response with `T`'s schema.
fn describe<T>(op: &mut Operation, reg: &mut SchemaRegistry)
where
    T: Schema + 'static,
{
    let schema = reg.subschema::<T>();
    let content = Some((MSGPACK_CONTENT_TYPE, schema));
    op.add_response(SUCCESS, "Successful Response", content);
}

impl<T: Dump + Schema + 'static> IntoResponse for MsgPack<T> {
    fn into_response(self) -> Response {
        respond(&self.0, &DumpOptions::default())
    }

    fn describe(op: &mut Operation, registry: &mut SchemaRegistry) {
        describe::<T>(op, registry);
    }
}

impl<T: Dump + Schema + 'static> IntoResponse for MsgPackDump<T> {
    fn into_response(self) -> Response {
        respond(&self.0, &self.1)
    }

    fn describe(op: &mut Operation, registry: &mut SchemaRegistry) {
        describe::<T>(op, registry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn values_round_trip_with_named_keys() {
        let value = json!({"id": 4, "tags": ["a", null], "ok": true});
        let bytes = to_msgpack(&value, &DumpOptions::new()).unwrap();
        let back: Value = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(back, value);
    }

    #[test]
    fn options_apply_before_encoding() {
        let value = json!({"a": null, "b": 1});
        let opts = DumpOptions::new().exclude_none();
        let bytes = to_msgpack(&value, &opts).unwrap();
        let back: Value = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(back, json!({"b": 1}));
    }

    #[test]
    fn responses_carry_the_media_type() {
        let response = MsgPack(json!({"x": 1})).into_response();
        let header = &response.headers()[http::header::CONTENT_TYPE];
        assert_eq!(header, MSGPACK_CONTENT_TYPE);
    }
}
