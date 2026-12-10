# siderite-macros

Procedural macros for [siderite]: route attributes, `routes![]`, and the
`Model`, `Validate` and `Schema` derives.

> Do not depend on this crate directly. The macros are re-exported by the
> facade crate [`siderite-web`][facade], and the generated code refers to
> `::siderite::...` paths, so it only compiles with the facade as a
> dependency. Import them with `use siderite::prelude::*;`.

## Route attributes

`#[get]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]`, `#[head]`,
`#[options]` and `#[ws]` (a WebSocket `GET`) attach a route and its
OpenAPI metadata to an `async fn`. `routes![a, module::b]` collects them.

```rust
use siderite::prelude::*;

/// Create a user.
///
/// Stores the user and returns it.
#[post("/users", status = 201, response_model = UserOut, tag = "users")]
async fn create_user(Json(input): Json<UserIn>) -> Json<UserOut> {
    Json(UserOut::from(input))
}

let app = App::new().routes(routes![create_user]);
```

| Argument | Default | Effect |
|---|---|---|
| `operation_id` | function name | OpenAPI `operationId` |
| `summary` | first doc-comment line | OpenAPI summary |
| `description` | remaining doc-comment lines | OpenAPI description |
| `status` | 200 | Success status at runtime and in the document |
| `response_model = T` | return type | Documents the success body as `T` |
| `tag` / `tags(...)` | none | OpenAPI tags |
| `deprecated`, `hidden` | off | Mark deprecated, or serve without documenting |

Mistakes are compile errors with spans on the offending token: a path
that is not a literal or does not start with `/`, unbalanced braces,
invalid or duplicate `{param}` names, unknown or duplicate arguments, a
status outside 100..=599, and non-`async` or generic handlers.

## `#[derive(Validate, Schema)]`

Request validation (coercion, constraints, aliases, string transforms)
and JSON Schema / OpenAPI generation from the same attributes, compatible
with the common `serde` attributes. `Schema` also implements `Dump` for
types that derive `Serialize`.

```rust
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

## `#[derive(Model)]`

ORM metadata, typed field constants (`User::name`), the `Model`
implementation and relation accessors (`fetch_<fk>`, reverse querysets,
many-to-many managers).

```rust
#[derive(Model, Serialize, Deserialize, Schema, Debug, Clone)]
#[model(table = "posts", ordering = ["-published_at"])]
pub struct Post {
    #[field(primary_key, auto)]
    pub id: i64,
    #[field(max_length = 200)]
    pub title: String,
    #[field(related_name = "posts", on_delete = "cascade")]
    pub author: ForeignKey<Author>,
    pub published_at: DateTime<Utc>,
}
```

One struct can derive `Model`, `Validate`, `Schema`, `Serialize` and
`Deserialize`; each derive reads its own `#[field(...)]` keys, and unknown
keys are compile errors.

## `#[model_hooks]` and `#[receiver]`

`#[model_hooks]` on an inherent `impl` block registers field and model
validators (`#[field_validator]`, `#[model_validator]`), computed fields
(`#[computed_field]`) and serializers. `#[receiver]` declares an ORM
signal receiver.

## Documentation

- [Routing guide][routing]
- [Validation guide][validation]
- [Models guide][models]
- [Field attributes reference][fields]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[routing]: https://ssraavi.github.io/siderite/guides/http/routing/
[validation]: https://ssraavi.github.io/siderite/guides/http/validation/
[models]: https://ssraavi.github.io/siderite/guides/data/models/
[fields]: https://ssraavi.github.io/siderite/reference/field-attributes/
[docs]: https://docs.rs/siderite-macros
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT
