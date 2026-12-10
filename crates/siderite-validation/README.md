# siderite-validation

Pydantic v2-inspired validation, serialization options and JSON Schema
metadata for [siderite]. It is built from Rust traits and derives rather
than runtime type inspection: the same `#[field(...)]` attribute drives
the checks and the documented schema, so the constraints you enforce are
the constraints that appear in OpenAPI.

> Applications normally depend on the facade crate
> [`siderite-web`][facade]. The derives (`#[derive(Validate, Schema)]`,
> `#[model_hooks]`) generate code that refers to `::siderite::...` paths,
> and this crate is available there as `siderite::validation`.

## Example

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

As a handler argument, `Json<CreateUser>` runs the whole pipeline; the
handler is not called for invalid input and the client receives a `422`
problem document listing every error:

```json
{
  "status": 422,
  "errors": [
    {"location": ["body", "userName"], "code": "too_short",
     "message": "should have at least 2 items/characters"},
    {"location": ["body", "email"], "code": "invalid_email",
     "message": "invalid email address"}
  ]
}
```

Outside HTTP, run the same pipeline yourself:

```rust
use siderite::validation::{ValidationContext, parse_json};

let input = r#"{"userName": "ann", "email": "ann@example.com"}"#;
match parse_json::<CreateUser>(input, ValidationContext::new()) {
    Ok(user) => println!("{}", user.user_name),
    Err(err) => {
        for e in err.errors {
            println!("{:?} {}: {}", e.location, e.code, e.message);
        }
    }
}
```

## The pipeline

1. Model before-validators on the raw value.
2. Field walk: aliases, missing keys, extra keys.
3. Field before-validators, then type-driven `prepare`: each type checks,
   and in lax mode coerces, its own part of the input (`"42"` to an
   integer, `"yes"` to `true`, string trimming and case). All errors are
   collected before anything is deserialized.
4. Field constraints (`min_length`, `ge`, `pattern`, ...).
5. Serde deserialization.
6. Field after-validators, then model after-validators.

Query strings, forms and path segments are text input: string-to-number
coercion is always allowed for them, even in strict mode.

## Main items

| Item | Purpose |
|---|---|
| `Validate` | `prepare` (coercion and checks on raw input) and `validate` (constraints and validators on the typed value) |
| `parse_value`, `parse_json` | The full pipeline, like `model_validate` |
| `ValidationContext`, `ModelConfig` | Locations, strictness, string transforms, extra-key policy, user data |
| `ValidationError`, `FieldError` | Every violation with its location and a Pydantic-style code |
| `ModelHooks` | Field and model validators (`before`, `after`, `plain`, `wrap`), computed fields, serializers |
| `Dump`, `DumpOptions` | `model_dump`-style output: `exclude_none`, `exclude_defaults`, `exclude_unset`, `include`, `exclude` |
| `FieldsSet` | Tracks which fields the input set, for `exclude_unset` |
| `Change<T>` | A `PATCH` field that tells "absent" from "set to `null`" |
| `Schema`, `SchemaRegistry` | JSON Schema 2020-12 / OpenAPI 3.1 metadata with named components |
| `rules`, `types` | Reusable rules and constrained types |

## Field constraints

`#[field(...)]` keys: `min_length`, `max_length`, `pattern`, `email`,
`gt`, `ge`, `lt`, `le`, `multiple_of`, `validation_alias`,
`serialization_alias`, `default`, `default_factory`, `strict`, `exclude`,
`fields_set`, `validator = path`, and the schema annotations `title`,
`description` and `examples(...)`.

`#[model_config(...)]` keys: `strict`, `extra = "ignore" | "forbid" |
"allow"`, `populate_by_name`, `str_strip_whitespace`, `str_to_lower`,
`str_to_upper`, `hooks`.

## Hooks

```rust
use siderite::validation::FieldError;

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

    #[computed_field]
    fn display_name(&self) -> String {
        format!("@{}", self.user_name)
    }
}
```

## Constrained types

`ConstrainedString<MIN, MAX>`, `Email`, `SecretString` (redacted in
`Debug`, `Display` and output), `BoundedI64<MIN, MAX>`, `PositiveInt`,
`NonNegativeInt`, `NegativeInt`, `Url`, `HttpUrl`, `IpAddress`,
`Ipv4Address`, `Ipv6Address`, `Uuid`, `Decimal<MAX_DIGITS,
DECIMAL_PLACES>`, `BoundedFloat<B>` and `ConstrainedVec<T, MIN, MAX>`.

The ORM's column types are field types as well: `chrono` dates and times
(`DateTime<Utc>`, `NaiveDateTime`, `NaiveDate`, `NaiveTime`),
`uuid::Uuid` and `rust_decimal::Decimal` validate and document themselves
as formatted strings, so one struct can derive `Model`, `Validate` and
`Schema`.

## Documentation

- [Validation guide][guide]
- [Pydantic v2 mapping][pydantic]
- [Field attributes][fields]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[guide]: https://ssraavi.github.io/siderite/guides/http/validation/
[pydantic]: https://ssraavi.github.io/siderite/reference/pydantic/
[fields]: https://ssraavi.github.io/siderite/reference/field-attributes/
[docs]: https://docs.rs/siderite-validation
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT
