# siderite-openapi

OpenAPI 3.1 document model and generation for [siderite]: typed,
serializable OpenAPI structures, a document builder that deduplicates
schemas into `components.schemas`, and the HTML pages for Swagger UI and
ReDoc.

This crate knows nothing about HTTP servers. In a siderite application
`siderite-core` feeds it the operations described by each handler's
signature and serves the result at `/openapi.json`, `/docs` and
`/redoc`, so you rarely use it directly. It is re-exported by the facade
crate [`siderite-web`][facade] as `siderite::openapi`.

## Example

```rust
use siderite_openapi::{
    DocumentBuilder, HttpMethod, Operation, Parameter, ParameterLocation,
    SchemaObject,
};

let mut builder = DocumentBuilder::new("Example", "1.0.0")
    .description("A small API");

let mut get_user = Operation {
    summary: Some("Get user".into()),
    tags: vec!["users".into()],
    ..Default::default()
};
get_user.add_parameter(Parameter::new(
    "id",
    ParameterLocation::Path,
    true,
    SchemaObject::of_type("integer"),
));
get_user.add_response("200", "OK", None);
builder.add_operation("/users/{id}", HttpMethod::Get, get_user);

let document = builder.build()?;
let json = document.to_value(); // serde_json::Value, "openapi": "3.1.0"
```

## What is included

- **`model`**: `OpenApi`, `Info`, `PathItem`, `Operation`, `Parameter`,
  `RequestBody`, `MediaType`, `Response` and `Components` (schemas and
  security schemes), all serializable to OpenAPI 3.1 JSON.
- **`DocumentBuilder`**: collects operations against a shared
  `SchemaRegistry`. Named schemas are emitted once under
  `components.schemas` and referenced with `$ref`; recursive types work.
  Unnamed path parameters are named from the template, and template
  parameters without a schema get a `string` schema.
- **Build-time checks**: duplicate `(path, method)` pairs, duplicate
  `operationId`s and two Rust types claiming one schema name are errors
  (`OpenApiError`), never silent overwrites.
- **`ui`**: `swagger_ui_html` and `redoc_html` render the documentation
  pages for a given spec URL.

Generated documents are validated against the official OpenAPI 3.1 JSON
Schema in this crate's tests.

## Documentation

- [OpenAPI guide][guide]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[guide]: https://ssraavi.github.io/siderite/guides/http/openapi/
[docs]: https://docs.rs/siderite-openapi
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT
