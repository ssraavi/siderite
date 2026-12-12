# Supabase

Supabase is PostgreSQL, so it uses the native PostgreSQL backend
(`postgres-native`, the `siderite-cli` feature `postgres`). Every
connection string the Supabase dashboard offers works unchanged.

| Supabase connection | Port | Mode Siderite uses |
|---|---|---|
| Direct (`db.<ref>.supabase.co`) | 5432 | session: prepared, cached statements |
| Session pooler (`*.pooler.supabase.com`) | 5432 | session |
| Transaction pooler (`*.pooler.supabase.com`) | 6543 | transaction, detected from host and port |

```toml
# siderite.toml
[databases.default]
url = "postgres://postgres.<ref>:<password>@aws-0-<region>.pooler.supabase.com:6543/postgres?sslmode=require"
```

Use the transaction pooler for many short-lived connections (serverless,
several app replicas) and the direct connection or the session pooler
for a long-running server.

## Transaction pooler

A transaction-mode pooler gives each transaction, or each statement
outside one, to whichever server connection is free, so nothing can
outlive a transaction. In transaction mode the backend:

- sends every statement **unnamed** (parse, bind and execute in one
  round trip), so no prepared statement is left on a shared server
  connection. `statement_cache` has no effect;
- sets the time zone to UTC **per transaction** (`SET LOCAL`). ORM
  queries and raw reads outside a transaction open a short transaction
  for each statement, adding a begin and an end round trip. Raw execution
  and scripts outside transactions retain autocommit for commands such as
  `VACUUM`. Use an explicit transaction for raw writes that need UTC;
- refuses `NativePgOptions::session_setup`, whose session `SET`s would
  reach other clients. Use a [scope](#per-request-settings-and-row-level-security)
  or `ALTER ROLE ... SET` instead;
- learns accessible enums, domains and column types when a connection
  opens. A type created later or an extension type used only in an
  expression can produce an error suggesting a cast to a built-in type
  (`::text`) or a reconnect.

Detection covers Supabase's pooler. For PgBouncer or another pooler in
transaction mode, add a URL key (Siderite removes these keys before the
driver and `dbshell` see the URL):

| Key | Values | Effect |
|---|---|---|
| `pooler` | `session`, `transaction` | force the mode |
| `pgbouncer` | `true` | same as `pooler=transaction` (Prisma's spelling) |
| `statement_cache` | count | prepared statements per connection (session mode) |
| `session_port` | port | session endpoint on the same hosts, for migrations |

`NativePgOptions::pooler` (`PoolerMode::Auto`, `Session`,
`Transaction`) sets the same in code; a URL key wins.

## Migrations

Migrations hold a session advisory lock, which a transaction pooler
cannot keep. On Supabase's transaction pooler the backend takes that
lock, and runs the migrations, on one connection to the session pooler
(same host, port 5432) automatically, so `siderite migrate` works with
the 6543 URL. For another pooler, name its session port with
`session_port=<port>`, or point `migrate` at the direct connection;
without either, `migrate` fails with an error saying so.

## Per-request settings and row-level security

`siderite_backends::postgres::scope` wraps a `Db` so that every
transaction starts with `set_config(name, value, true)` calls. The
values end with the transaction, so they never leak to another request
through the pool, and they work in both modes. `Scope::supabase` sets
what Supabase's `auth.uid()`, `auth.jwt()` and `auth.role()` read: the
`role` claim as the role (`anon` when absent) and the claims as
`request.jwt.claims`.

```rust
use siderite_backends::postgres::scope::{Scope, scoped};

// `claims`: the payload of a Supabase access token you have verified.
let db = scoped(&db, Scope::supabase(&claims))?;
let todos = Todo::objects(&db).all().await?; // RLS policies apply

// Any setting: a schema, a tenant key for your own policies.
let tenant = Scope::new()
    .setting("search_path", "app")
    .setting("app.tenant_id", &tenant_id);
let db = scoped(&db, tenant)?;
```

A statement on a scoped handle outside a transaction runs in one of its
own (`BEGIN` with the settings, the statement, `COMMIT`); a transaction
opened on it (`db.transaction(...)`) starts with the settings in the same
round trip as `BEGIN`. Inside a transaction you opened on a plain handle,
call `scope.apply(&tx).await?`. Values are sent as escaped literals, never
spliced as SQL. Verify the JWT before building a scope from it: the
database trusts whatever claims it is given.

The connecting user must be a member of every role a scope switches to.
Supabase's `postgres` user is a member of `anon`, `authenticated` and
`service_role`.

## TLS

Supabase accepts TLS on every endpoint. `sslmode=require` encrypts
without checking the certificate. For `sslmode=verify-full`, download the
project's CA certificate (Dashboard, Database settings, SSL
configuration) and pass it as `sslrootcert`:

```text
postgres://...:6543/postgres?sslmode=verify-full&sslrootcert=/etc/ssl/supabase-ca.crt
```

## Checked SQL and `dbshell`

`siderite sql` (the SQL macros' describe step) works through the
transaction pooler: it runs inside a transaction and cleans up after
itself. `siderite dbshell` hands `psql` the URL without Siderite's
pooler keys.

## Further detail

- **Where it lives.** URL keys and detection:
  `siderite-backends/src/postgres/native/pooler.rs`. Unnamed statements,
  type learning and orphan cleanup: `native/pool.rs`. The scope wrapper:
  `src/postgres/scope.rs`. `Backend::begin_with_script` (siderite-orm)
  lets a wrapper add statements to `BEGIN` in one round trip; the native
  PostgreSQL backend sends both as one script.
- **Type learning.** tokio-postgres looks up a type it does not know
  (enum, domain, extension type) with named statements, which a
  transaction pooler can move between server connections. So each new
  connection, inside one transaction, reads the enums, domains and
  column types the connecting role can use outside the system schemas
  (and their array types),
  prepares one probe `SELECT NULL::t1, ...` to load them all, and drops
  every `s<n>` named statement on that server session before and after
  (orphans left by any tokio-postgres client; PgBouncer's own are named
  `PGBOUNCER_<n>`). The same cleanup wraps `describe` and the schema
  fingerprint, and those connections are closed afterwards.
- **Errors.** A lost or clashing named statement (`26000`, `42P05`)
  behind a transaction pooler closes the connection and returns a
  database error with the cast hint. ORM statements and raw reads roll
  back on this error. A low-level raw command in autocommit can report an
  error after the server has committed it. Restart, or wait for new
  connections, after adding types.
- **Migration lock.** `begin_schema(false)` in transaction mode leases
  from a one-connection pool on the session port (named statements,
  no cache) and closes it afterwards, as in session mode.
- **Tests.** `tests/postgres_pooler.rs` (siderite-backends) needs a
  PgBouncer in transaction mode with `max_prepared_statements = 0`
  (`POOLER_URL`) and the same database directly (`DATABASE_URL`). The
  whole `tests/postgres.rs` suite also runs through the pooler: set
  `DATABASE_URL` to the pooler URL with `?pgbouncer=true`. The migration
  suites run with `?pgbouncer=true&session_port=<direct port>`. See
  [TESTING.md](TESTING.md#live-database-tests).
