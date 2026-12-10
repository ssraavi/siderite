# Validation and serialization

> Generated from the website pages ([guides/http/validation](https://ssraavi.github.io/siderite/guides/http/validation/), [reference/field-attributes](https://ssraavi.github.io/siderite/reference/field-attributes/)),
> followed by reference detail that is only kept here.

## Validation

siderite validation is modelled on Pydantic v2, built from Rust traits and
derives rather than runtime type inspection.

```rust
use siderite::prelude::*;

#[derive(Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
#[model_config(extra = "forbid", str_strip_whitespace)]
struct CreateUser {
    #[field(min_length = 2, max_length = 50)]
    user_name: String,
    #[field(email)]
    email: String,
    #[field(ge = 13)]
    age: Option<u8>,
}
```

`Json<CreateUser>` as a handler argument runs the whole pipeline. When the
input is invalid, the handler is not called. The client gets a **422**
problem document that lists every error, not just the first:

```json
{
  "type": "about:blank",
  "title": "Unprocessable Entity",
  "status": 422,
  "detail": "The request could not be processed; see `errors` for details.",
  "errors": [
    {"location": ["body", "userName"], "code": "too_short", "message": "should have at least 2 items/characters"},
    {"location": ["body", "email"], "code": "invalid_email", "message": "invalid email address"},
    {"location": ["body", "role"], "code": "extra_forbidden", "message": "extra inputs are not permitted"}
  ]
}
```

Error locations use the key the client actually sent (an alias if one was
used). Codes follow Pydantic names where one exists (`int_parsing`,
`missing`, `extra_forbidden`).

### Pipeline

1. **Model before-validators** on the raw JSON / query / form value.
2. **Field walk** — aliases, missing keys, extra keys.
3. **Field before-validators**, then **type-driven `prepare`**: each type
   checks, and in lax mode coerces, its own part of the input (integers
   accept `"42"` and `3.0`; `bool` accepts `"yes"`, `"on"`, `1`; strings
   apply the model’s trim and case settings; constrained types check
   bounds). Coercion works through newtypes and aliases. All errors are
   collected before anything is deserialized.
4. **Field constraints** on the raw value (`min_length`, `ge`, …).
5. **Serde deserialize**. A property test checks that when `prepare`
   accepts an input, Serde accepts it too.
6. **Field after-validators**, then **model after-validators**.

Query strings, forms, and path segments count as *text input*:
string-to-number coercion is always allowed for them, even in strict mode.
A key that is repeated in a query string fills a `Vec` field.

### `#[model_config(...)]`

| Key | Meaning |
|---|---|
| `strict` | No lax coercion: `"1"` is not an integer, and `1` is not a bool |
| `extra = "ignore" \| "forbid" \| "allow"` | Unknown keys. Rust structs cannot store extras, so `allow` accepts them and then drops them. `#[serde(deny_unknown_fields)]` implies `forbid`, and `forbid` sets `additionalProperties: false` |
| `populate_by_name` | For aliased fields, the Rust field name is also accepted |
| `str_strip_whitespace`, `str_to_lower`, `str_to_upper` | Applied to every string field of this model |
| `hooks` | Required on **generic** models that have `#[model_hooks]` |

Settings apply only to the model they are declared on. Nested models use
their own settings.

### `#[field(...)]` validation keys

The same attribute is read by `Validate` and `Schema`, so the constraints
you check are the constraints that get documented. Key names always come
from Serde (`rename`, `rename_all`).

| Key | Validation | Schema |
|---|---|---|
| `min_length`, `max_length` | Characters in a string, or items in a list or map | `minLength` / `maxLength`, or `minItems` / `maxItems` |
| `pattern = "regex"` | Whole-value match. The regex is checked when the macro expands | `pattern` |
| `email` | Email format | `format: email` |
| `gt`, `ge`, `lt`, `le` | Numeric bounds | `exclusiveMinimum`, `minimum`, `exclusiveMaximum`, `maximum` |
| `multiple_of` | Divisibility | `multipleOf` |
| `validation_alias = "x"` | Extra accepted input key | — |
| `serialization_alias = "x"` | Output key written by `Dump` | Input key `writeOnly`, output key `readOnly` |
| `default = expr`, `default_factory = path` | Field becomes optional; Serde must also default it | Left out of `required` |
| `strict` | Strict mode for this field only | — |
| `exclude` | Left out of `dump` output | — |
| `fields_set` | The model's `FieldsSet` tracker for `exclude_unset` | Not documented |
| `validator = path` | Reusable after-validator, `fn(&T) -> Result<(), FieldError>` | — |
| `title`, `description`, `examples(...)` | — | Annotations |

The combined Validate + Model + Schema key list is in
[Field attributes](https://ssraavi.github.io/siderite/reference/field-attributes/).

### Hooks

```rust
#[model_hooks]
impl CreateUser {
    #[field_validator("user_name", mode = "after")]
    fn not_reserved(value: &str) -> Result<(), FieldError> {
        if value == "admin" {
            Err(FieldError::new("reserved", "name is reserved"))
        } else {
            Ok(())
        }
    }

    #[model_validator(mode = "after")]
    fn adult_email(&self) -> Result<(), FieldError> { Ok(()) }

    #[computed_field]
    fn display_name(&self) -> String { format!("@{}", self.user_name) }
}
```

Order:

1. Model before-validators.
2. For each field, in declaration order: before-validators, type `prepare`,
   constraints. A `plain` validator replaces `prepare` and the constraints;
   a `wrap` validator runs around them.
3. Serde deserialization.
4. Field after-validators, in declaration order.
5. Model after-validators.

The derives find `#[model_hooks]` on concrete types without being told. A
**generic** model such as `Page<T>` with hooks must declare
`#[model_config(hooks)]`. Field validators and serializers take
`(value: &FieldTy)`. A reusable `#[field(validator = path)]` runs right
after the field’s own checks, before the `#[model_hooks]` validators.

Field validators also take `mode = "plain"`, `fn(value: &mut Value)`,
which replaces the type’s coercion and the field’s constraints, and
`mode = "wrap"`, `fn(value: &mut Value, handler: &mut FieldHandler<'_>)`,
which runs around them: `handler.run(value)` records the standard errors,
`handler.try_run(value)` returns them so the validator can recover, and
`handler.report(errors)` records them later. A field can have one `wrap`
or `plain` validator. Model validators take only `before` and `after`.

### Serialization: `Dump`

`Json<T>` responses serialize through `Dump`, not directly with Serde.

- `#[derive(Schema)]` implements `Dump` for any type that also derives
  `Serialize`. Input-only types still compile. `#[schema(no_dump)]` opts
  out.
- Computed fields, field serializers, and model serializers are included,
  including those of nested models inside `Vec`, `Option`, or maps.
- `JsonDump(value, DumpOptions::new().exclude_none())` controls output per
  response. Options: `exclude_none`, `exclude_defaults`, `exclude_unset`,
  `include(FieldSet)`, `exclude(FieldSet)`.
- `exclude_unset` drops fields absent from the validated input. It needs
  a tracker field, `#[field(fields_set)] #[serde(default, skip_serializing)]
  set: FieldsSet`, which validation fills; models without one, and values
  built in code, dump every field.
- A hand-written type opts in with `impl Dump for T {}`, which uses plain
  Serde output.

Computed fields appear in OpenAPI as `readOnly` properties.

`exclude_unset` is not available: Serde does not record which fields were
explicitly set.

Ordinary derived models and lists now write response JSON directly without
building an intermediate JSON tree. The encoded body remains buffered until
serialization succeeds. Computed fields, serializer hooks, and
explicit dump options retain their existing behavior. Hand-written `Dump`
implementations remain compatible: the default `serialize_dump` method calls
`dump`, so custom output is never silently replaced by plain Serde output.
`DumpSerialize(&value, &options)` in `validation::dump` exposes the same
serialization path for other Serde consumers.

### Partial updates: `Change<T>`

A `PATCH` body needs to tell a field that was left out from one sent as `null`. `Change<T>` does: mark the field `#[serde(default)]`, and an absent field is `Change::Unchanged` while a present one is `Change::Set(value)`, with the value read as `T` reads it. So `Change<Option<T>>` is `Set(None)` for `null` (clear a nullable column), and for a `T` that does not accept `null` (`String`, numbers, `bool`) the body fails with 422. `prepare`, `validate`, `#[field(...)]` constraints and the schema are `T`'s; the field is not `required` in the schema because of `#[serde(default)]`. `change.apply(&mut row.field)` stores a set value and leaves the field alone otherwise.

```rust
#[derive(Deserialize, Validate, Schema)]
#[serde(deny_unknown_fields)]
pub struct BookPatch {
    #[field(min_length = 1)]
    #[serde(default)]
    pub title: Change<String>,
    #[serde(default)]
    pub pages: Change<Option<i32>>,
}
```

### Constrained types

| Type | Accepts |
|---|---|
| `ConstrainedString<MIN, MAX>` | String with MIN..=MAX characters |
| `Email` | Email-format string |
| `SecretString` | Redacted in `Debug`, `Display`, and serialized output |
| `BoundedI64<MIN, MAX>` | Integer in MIN..=MAX |
| `PositiveInt`, `NonNegativeInt`, `NegativeInt` | `> 0`, `>= 0`, `< 0` |
| `Url`, `HttpUrl` | `url` crate; `HttpUrl` only `http` / `https` |
| `IpAddress`, `Ipv4Address`, `Ipv6Address` | IP address strings |
| `Uuid` | Hyphenated or simple UUID, any version |
| `Decimal<MAX_DIGITS, DECIMAL_PLACES>` | Exact decimals. Strict mode accepts only strings |
| `BoundedFloat<B: FloatBounds>` | Finite floats (`UnitInterval`, `NonNegative`, `Positive`, or your own) |
| `ConstrainedVec<T, MIN, MAX>` | List with MIN..=MAX items |

The ORM column types are field types too, each a formatted JSON string:

| Type | Schema `format` | Errors |
|---|---|---|
| `DateTime<Utc>`, `DateTime<FixedOffset>`, `NaiveDateTime` | `date-time` | `datetime_type`, `datetime_parsing` |
| `NaiveDate` | `date` | `date_type`, `date_parsing` |
| `NaiveTime` | `time` | `time_type`, `time_parsing` |
| `uuid::Uuid` | `uuid` | `uuid_type`, `uuid_parsing` |
| `rust_decimal::Decimal` | `decimal` | `decimal_type`, `decimal_parsing` |

Input is parsed exactly as Serde parses it (RFC 3339 for `DateTime`, any
offset, stored as UTC). In lax mode a `Decimal` also accepts a JSON number.
Use the constrained `Uuid` and `Decimal<D, P>` above for stricter input.

`#[field(max_digits, decimal_places)]` on a plain field only documents the
limits (as `x-` schema extensions). Use the `Decimal` type to enforce them.

### Hand-written implementations

`impl Validate for T {}` opts a type in without checks. For text input
(query strings, forms), implement `prepare` as well; without it,
`?flag=true` remains a string. `siderite::validation::model::{prepare_object,
FieldSpec, check}` are the building blocks the derive uses.

### See also

- [Pydantic v2 mapping](https://ssraavi.github.io/siderite/reference/pydantic/)
- [Errors](https://ssraavi.github.io/siderite/guides/http/errors/)
- [OpenAPI 3.1](https://ssraavi.github.io/siderite/guides/http/openapi/)

## Field attributes

`#[field(...)]` is shared. Each derive reads the keys it understands.

- `Validate` and `Schema` ignore ORM keys.
- `Model` ignores validation keys except `max_length`, `max_digits`, and
  `decimal_places`, which become column metadata.
- Unknown keys are compile errors on `Model`. `Schema` ignores unknown
  keys so other derives can share the attribute.

Key names for JSON always come from Serde (`rename`, `rename_all`).

### Validation and schema

| Key | Validation | Schema |
|---|---|---|
| `min_length`, `max_length` | Characters or items | `minLength` / `maxLength` or `minItems` / `maxItems` |
| `pattern = "regex"` | Whole-value match; regex checked at expand time | `pattern` |
| `email` | Email format | `format: email` |
| `url` | — | `format: uri` (with `#[derive(Schema)]`) |
| `gt`, `ge`, `lt`, `le` | Numeric bounds | `exclusiveMinimum`, `minimum`, `exclusiveMaximum`, `maximum` |
| `multiple_of` | Divisibility | `multipleOf` |
| `validation_alias = "x"` | Extra accepted input key | — |
| `serialization_alias = "x"` | Output key written by `Dump` | Input key `writeOnly`, output key `readOnly` |
| `alias` | — | Schema annotation |
| `default = expr`, `default_factory = path` | Field optional; Serde must also default it | Left out of `required` |
| `strict` | Strict mode for this field | — |
| `exclude` | Left out of `dump` | — |
| `fields_set` | The model's `FieldsSet` tracker for `exclude_unset` | Not documented |
| `validator = path` | Reusable after-validator | — |
| `title`, `description`, `examples(...)` | — | Annotations |
| `max_digits`, `decimal_places` | Documented as `x-` extensions unless the type is `Decimal<D, P>` | column metadata for `Model` |

### ORM

| Key | Meaning |
|---|---|
| `primary_key` | Exactly one field |
| `auto` | Database-generated integer primary key |
| `unique`, `index` | Constraint / single-column index |
| `column = "name"` | Column name; default `{field}_id` for relations |
| `db_default = …` | Server-side default |
| `auto_now_add`, `auto_now` | `DbDefault::Now` |
| `on_delete = "cascade" \| "protect" \| "set_null" \| "set_default" \| "do_nothing"` | Relations only |
| `related_name = ".."` | Reverse accessor |
| `skip` | Not a column |

### Model-level

See [Models](https://ssraavi.github.io/siderite/guides/data/models/) for `#[model(...)]` and
[Validation](https://ssraavi.github.io/siderite/guides/http/validation/) for `#[model_config(...)]` and
`#[model_hooks]`.

### See also

- [Validation](https://ssraavi.github.io/siderite/guides/http/validation/)
- [Models](https://ssraavi.github.io/siderite/guides/data/models/)
- [Pydantic v2 mapping](https://ssraavi.github.io/siderite/reference/pydantic/)

## Further detail

### The pipeline

```mermaid
flowchart LR
    raw[raw JSON / query / form] --> bm[model before-validators]
    bm --> walk[field walk: aliases, missing, extra]
    walk --> bf[field before-validators]
    bf --> leaf[type-driven prepare: coercion + type checks]
    leaf --> cons[field constraints on raw value]
    cons --> serde[Serde deserialize]
    serde --> after[field after-validators, then model after-validators]
    after --> handler[handler]
```

1. **`Validate::prepare` runs on the raw value, and it is type driven.** Each type checks, and in lax mode coerces, its own part of the input:
   * integers accept `"42"` and `3.0`;
   * `bool` accepts `"yes"`, `"on"` and `1`;
   * strings apply the model's trim and case settings;
   * constrained types check their bounds.

   Because each type does this itself, coercion also works through newtypes and aliases. All errors are collected before anything is deserialized.
2. **Serde deserializes** the prepared value. A property test checks that when `prepare` accepts an input, Serde accepts it too.
3. **`Validate::validate` runs on the typed value.** Nested models, after-validators and model validators run here.

Query strings, forms and path segments count as *text input*: string-to-number coercion is always allowed for them, even in strict mode. A key that is repeated in a query string fills a `Vec` field.

### Model configuration: `#[model_config(...)]`

| Key | Meaning |
|---|---|
| `strict` | No lax coercion: `"1"` is not an integer, and `1` is not a bool. |
| `extra = "ignore" \| "forbid" \| "allow"` | What happens to unknown keys. Rust structs cannot store extra keys, so `allow` accepts them and then drops them. `#[serde(deny_unknown_fields)]` implies `forbid`, and `forbid` sets `additionalProperties: false` in the schema. |
| `populate_by_name` | For fields that have an alias, the Rust field name is also accepted as an input key. |
| `str_strip_whitespace`, `str_to_lower`, `str_to_upper` | Transforms applied to every string field of this model. |
| `hooks` | Required on **generic** models that have `#[model_hooks]`; see below. |

Settings apply only to the model they are declared on. Nested models use their own settings, as in Pydantic.

### Field configuration: `#[field(...)]`

The same attribute is read by both `#[derive(Validate)]` and `#[derive(Schema)]`, so the constraints you validate are the constraints that get documented.

| Key | Validation | Schema |
|---|---|---|
| `min_length`, `max_length` | Characters in a string, or items in a list or map | `minLength`/`maxLength`, or `minItems`/`maxItems` |
| `pattern = "regex"` | Whole-value match. The regex is checked when the macro expands. | `pattern` |
| `email` | Email format check | `format: email` |
| `gt`, `ge`, `lt`, `le` | Numeric bounds, compared exactly for integers | `exclusiveMinimum`, `minimum`, `exclusiveMaximum`, `maximum` |
| `multiple_of` | Divisibility | `multipleOf` |
| `validation_alias = "x"` | Extra accepted input key | — |
| `serialization_alias = "x"` | Output key written by `Dump` | Input key `writeOnly`, output key `readOnly` |
| `default = expr`, `default_factory = path` | Field becomes optional; Serde must also default it | Field left out of `required` |
| `strict` | Strict mode for this field only | — |
| `exclude` | Left out of `dump` output | — |
| `fields_set` | Marks the model's `FieldsSet` tracker, used by `exclude_unset` | Not documented |
| `validator = path` | Reusable after-validator, `fn(&T) -> Result<(), FieldError>` | — |
| `title`, `description`, `examples(...)` | — | Annotations |

Key names come from Serde (`rename`, `rename_all`). Error locations use the key the client actually sent, which may be an alias.

A field can read and write different names, as with Pydantic's `validation_alias` and `serialization_alias`:

```rust
#[derive(Serialize, Deserialize, Validate, Schema)]
struct Account {
    #[field(validation_alias = "login", serialization_alias = "handle")]
    user_name: String,
}
```

Input is read from `user_name` or `login`; `Dump` output (and so `Json<T>` responses) writes `handle`. Plain `serde_json::to_value` still writes the Serde key. Dump `include`/`exclude` sets name output keys. The schema documents the input key as `writeOnly` and the output key as `readOnly`, so OpenAPI shows each only in the direction it applies to. An output name may not repeat another field's input or output name, and enum variants do not support it (their output is plain Serde).

#### `wrap` and `plain` field validators

Like Pydantic's, these validators control a field's standard preparation: its type's `prepare` (coercion and type checks) followed by its `#[field(...)]` constraints. Both run on the raw input, after the field's before-validators. A field can have one of them.

* `mode = "plain"`: `fn(value: &mut Value) -> Result<(), FieldError>` **replaces** the standard preparation, so the type's coercion and the field's constraints do not run. The value it leaves must still deserialize into the field type; if it does not, the request fails with an `invalid` error at the field.
* `mode = "wrap"`: `fn(value: &mut Value, handler: &mut FieldHandler<'_>) -> Result<(), FieldError>` runs **around** it. `handler.run(value)` runs the standard preparation and records its errors; `handler.try_run(value)` returns them instead, so the validator can recover (for example, by substituting a default) or record them later with `handler.report(errors)`. Coercions are applied to `value` in place, so code after the handler sees the coerced value.

```rust
#[model_hooks]
impl Order {
    #[field_validator("quantity", mode = "wrap")]
    fn one_if_invalid(value: &mut Value, handler: &mut FieldHandler<'_>) -> Result<(), FieldError> {
        if handler.try_run(value).is_err() {
            *value = Value::from(1);
        }
        Ok(())
    }
}
```

After-validators and the typed `Validate::validate` still run after deserialization. Model validators support only `before` and `after`: a model's typed value is built by Serde, so there is no inner step to wrap.

### Serialization: `Dump`

`Json<T>` responses are serialized through `Dump`, not directly with Serde:

* `#[derive(Schema)]` implements `Dump` for any type that also derives `Serialize`. The impl is emitted under a trait bound, so input-only types still compile. `#[schema(no_dump)]` opts out explicitly.
* Computed fields, field serializers and model serializers are included, including those of nested models inside `Vec`, `Option` or maps.
* Use `JsonDump(value, DumpOptions::new().exclude_none())` to control the output per response. The available options are `exclude_none`, `exclude_defaults`, `exclude_unset`, `include(FieldSet)` and `exclude(FieldSet)`.
* A hand-written type opts in with `impl Dump for T {}`, which uses plain Serde output.

#### `exclude_unset`

Serde does not record which keys were present, so a model that should support `exclude_unset` declares a tracker field, like Pydantic's `model_fields_set`:

```rust
#[derive(Serialize, Deserialize, Validate, Schema)]
struct Settings {
    #[serde(default)]
    dark_mode: bool,
    language: Option<String>,
    #[field(fields_set)]
    #[serde(default, skip_serializing)]
    set: FieldsSet,
}
```

Validation records the fields present in the input (under any accepted name, `null` included) in `set`; the client cannot send it, and it is neither serialized nor documented. `DumpOptions::new().exclude_unset()` then drops the other fields, and nested models apply their own trackers. A `FieldsSet::default()` (a value built in code) counts every field as set, and models without a tracker are dumped in full. A tracked model holds at most 128 input fields.

Computed fields appear in the OpenAPI schema as `readOnly` properties.

#### MessagePack

With the `msgpack` feature, `MsgPack(value)` and `MsgPackDump(value, options)` answer with MessagePack (`application/vnd.msgpack`) instead of JSON. They serialize through `Dump` like `Json` and `JsonDump`, so computed fields, serializers and dump options apply, and structs are encoded as maps keyed by name so the output matches the schema. OpenAPI documents the same schema under the MessagePack media type. `siderite::msgpack::to_msgpack(&value, &options)` encodes without building a response.

Ordinary derived models and containers serialize response JSON directly,
without allocating an intermediate JSON tree. The encoded body remains
buffered until serialization succeeds. Hooks and explicit options
retain the value-based path. Existing custom `Dump::dump` implementations
remain authoritative through the default `Dump::serialize_dump` fallback.
The borrowed `validation::dump::DumpSerialize(&value, &options)` adapter
exposes this behavior to Serde consumers. An override of `serialize_dump`
must preserve the output and failure semantics of `dump`.

### Constrained types

| Type | Accepts |
|---|---|
| `ConstrainedString<MIN, MAX>` | A string with MIN..=MAX characters |
| `Email` | A string in email format |
| `SecretString` | A string that is redacted in `Debug`, `Display` and serialized output |
| `BoundedI64<MIN, MAX>` | An integer in MIN..=MAX |
| `PositiveInt` | An integer > 0 |

| `Url`, `HttpUrl` | Any URL the `url` crate parses; `HttpUrl` only `http`/`https` |
| `IpAddress`, `Ipv4Address`, `Ipv6Address` | IP address strings |
| `Uuid` | Hyphenated or simple UUID, any version |
| `Decimal<MAX_DIGITS, DECIMAL_PLACES>` | Exact decimals. Strict mode accepts only strings. Enforces Pydantic's total-digit, decimal-place and whole-digit limits. |
| `BoundedFloat<B: FloatBounds>` | Finite floats within bounds (`UnitInterval`, `NonNegative`, `Positive`, or your own) |
| `NonNegativeInt`, `NegativeInt` | Integers >= 0 and < 0 |
| `ConstrainedVec<T, MIN, MAX>` | A list with MIN..=MAX items |

`#[field(max_digits, decimal_places)]` on a plain field only documents the limits (as `x-` schema extensions). Use the `Decimal` type to enforce them.

### Hand-written implementations

`impl Validate for T {}` opts a type in without any checks. For text input such as query strings and forms, implement `prepare` as well. Without it, values are not coerced, so `?flag=true` remains a string. `siderite::validation::model::{prepare_object, FieldSpec, check}` provide the same building blocks the derive uses.

### Deferred

* `wrap` model validators: a model's typed value is built by Serde, so there is no inner step to wrap.
