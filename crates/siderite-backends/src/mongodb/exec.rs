//! The MongoDB executor: [`MongoBackend`] and its transactions.

use super::compile::{
    CompiledDelete, CompiledInsert, CompiledQuery, CompiledUpdate, CompiledWrite, FindQuery, Keys,
    Read, UpdateSpec, compile_query, compile_write,
};
use super::decode::{Collect, Decoder, doc_to_row, raw_id};
use super::keys::Counters;
use super::keys::KeyAllocator;
#[cfg(feature = "mongodb-native")]
use super::native::{DataPath, Native, NativeOptions, NativeState, try_write, url_millis};
use ::mongodb::bson::raw::RawDocument;
use ::mongodb::bson::{Bson, Document, doc};
use ::mongodb::error::{Error as DriverError, ErrorKind};
#[cfg(feature = "mongodb-native")]
use ::mongodb::options::ClientOptions;
use ::mongodb::options::{CollectionOptions, ReadPreference, SelectionCriteria};
use ::mongodb::{Client, ClientSession, Collection, Database};
use async_trait::async_trait;
use siderite_orm::{
    Backend, BackendCapabilities, BackendCapabilityError, BackendError, BackendKind, ExecResult,
    Executor, Feature, IsolationLevel, OrmError, QueryError, QueryPlan, QueryResult, RowSink,
    Transaction, Value, WritePlan,
};
use std::sync::Arc;
use tokio::sync::Mutex;

type Res<T> = Result<T, OrmError>;

/// MongoDB adapter: compiles plans to `find` commands, filters and
/// pipelines and runs them.
///
/// Collections are named after tables. The primary-key column of a
/// collection is stored as `_id` (see [`Keys`]); rows come back with `_id`
/// renamed to that column. Integer keys that a plan does not supply are
/// generated from a counter collection, `siderite_counters`, in blocks (see
/// [`MongoBackend::with_key_block_size`]).
///
/// Clones share the connection pool and the cached key blocks.
///
/// With the `mongodb-native` feature, [`connect_native`](Self::connect_native)
/// also opens the native data path for reads and writes (see the
/// [module docs](crate::mongodb#native-data-path)).
#[derive(Debug, Clone)]
pub struct MongoBackend {
    client: Client,
    db: Database,
    keys: Arc<Keys>,
    key_blocks: Arc<KeyAllocator>,
    #[cfg(feature = "mongodb-native")]
    native: NativeState,
}

impl MongoBackend {
    /// Connect to `url` and use database `database`.
    ///
    /// # Errors
    /// [`BackendError::Connection`] if the URL is invalid or no server can be
    /// reached.
    pub async fn connect(url: &str, database: &str) -> Result<Self, BackendError> {
        let client = Client::with_uri_str(url)
            .await
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        Self::connect_client(client, database).await
    }

    pub(crate) async fn connect_client(
        client: Client,
        database: &str,
    ) -> Result<Self, BackendError> {
        client
            .database("admin")
            .run_command(doc! { "ping": 1_i32 })
            .await
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        Ok(Self::from_client(client, database))
    }

    /// Use an existing client.
    pub fn from_client(client: Client, database: &str) -> Self {
        Self {
            db: client.database(database),
            client,
            keys: Arc::new(Keys::default()),
            key_blocks: Arc::new(KeyAllocator::default()),
            #[cfg(feature = "mongodb-native")]
            native: NativeState::Off,
        }
    }

    /// Connect like [`connect`](Self::connect) and, when the deployment
    /// qualifies, send reads and writes outside transactions on the native
    /// `OP_MSG` path (feature `mongodb-native`; writes are retryable as on
    /// the driver path).
    ///
    /// The native pool supports verified TLS (including `tlsCAFile`),
    /// SCRAM-SHA-256 credentials and load-balanced endpoints. It tries
    /// SCRAM-SHA-256 when a username and password are supplied without a
    /// mechanism. Other mechanisms use the driver path.
    /// A non-primary read preference requires a
    /// router on the native path. The pool needs a writable MongoDB 5.0+
    /// server reachable from the seed list. If it cannot open, the backend
    /// uses the driver for everything; [`data_path`](Self::data_path)
    /// and [`native_ineligibility`](Self::native_ineligibility) say which
    /// path is active and why. The driver client is set up either way and
    /// runs transactions, admin commands, index creation and whatever the
    /// native pool cannot start (no primary known yet).
    ///
    /// # Errors
    /// [`BackendError::Connection`] if the URL is invalid or no server can be
    /// reached by the driver.
    #[cfg(feature = "mongodb-native")]
    pub async fn connect_native(url: &str, database: &str) -> Connected {
        let options = NativeOptions::default();
        Self::connect_native_with(url, database, options).await
    }

    /// [`connect_native`](Self::connect_native) with explicit pool
    /// settings.
    ///
    /// # Errors
    /// [`BackendError::Connection`] if the URL is invalid or no server can be
    /// reached by the driver.
    #[cfg(feature = "mongodb-native")]
    pub async fn connect_native_with(
        url: &str,
        database: &str,
        options: NativeOptions,
    ) -> Connected {
        let parsed = ClientOptions::parse(url)
            .await
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        let wait_timeout = url_millis(url, "waitQueueTimeoutMS");
        Self::connect_native_options(parsed, database, options, wait_timeout).await
    }

    /// Open the native data path using parsed driver options, including a
    /// programmatically configured Stable API.
    ///
    /// # Errors
    /// [`BackendError::Connection`] if the driver options are invalid or
    /// the driver cannot reach the deployment.
    #[cfg(feature = "mongodb-native")]
    pub async fn connect_native_with_client_options(
        client_options: ClientOptions,
        database: &str,
        options: NativeOptions,
    ) -> Connected {
        Self::connect_native_options(client_options, database, options, None).await
    }

    #[cfg(feature = "mongodb-native")]
    async fn connect_native_options(
        parsed: ClientOptions,
        database: &str,
        options: NativeOptions,
        wait_timeout: Option<std::time::Duration>,
    ) -> Connected {
        let client = Client::with_options(parsed.clone())
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        let mut backend = Self::connect_client(client, database).await?;
        let db = &backend.db;
        backend.native = NativeState::connect(&parsed, wait_timeout, db, &options).await;
        Ok(backend)
    }

    /// Which path reads and writes outside transactions take.
    #[cfg(feature = "mongodb-native")]
    pub fn data_path(&self) -> DataPath {
        self.native.data_path()
    }

    /// Why [`connect_native`](Self::connect_native) fell back to the
    /// driver (`None` when the native path is active or was not requested).
    #[cfg(feature = "mongodb-native")]
    pub fn native_ineligibility(&self) -> Option<&str> {
        self.native.ineligibility()
    }

    /// Set which column of each collection is stored as `_id` (default: a
    /// column named `id`).
    #[must_use]
    pub fn with_keys(mut self, keys: Keys) -> Self {
        self.keys = Arc::new(keys);
        self
    }

    /// Reserve generated keys `size` at a time (default 64).
    ///
    /// An insert that omits its key takes the next keys from a block this
    /// backend reserved earlier; only when the block cannot serve the whole
    /// insert does it reserve a new block of `max(rows, size)` keys with one
    /// `$inc` on the collection's `siderite_counters` document (the rest of
    /// the old block is skipped). A bulk insert always gets consecutive keys
    /// in input order. Clones of the backend and its transactions share the
    /// blocks, so call this before cloning.
    ///
    /// Keys reserved but never used are gaps: the rest of a block when the
    /// process stops, and keys of rolled-back inserts. Processes reserve
    /// separate blocks, so keys from different processes interleave and do
    /// not follow insertion order across processes. `1` restores one counter
    /// round trip per insert, with the counter always at the last key
    /// handed out; `0` is treated as `1`.
    #[must_use]
    pub fn with_key_block_size(mut self, size: u32) -> Self {
        self.key_blocks = Arc::new(KeyAllocator::new(size));
        self
    }

    /// The database this adapter works in.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Run a database command (`db.runCommand`), the escape hatch for what
    /// plans cannot express.
    ///
    /// # Errors
    /// [`BackendError`] when the server rejects the command.
    pub async fn raw_command(&self, command: Document) -> Res<Document> {
        self.db
            .run_command(command)
            .await
            .map_err(|e| map_error(&e).into())
    }

    /// Run a raw MongoDB query command and stream its result documents.
    ///
    /// Use this for commands that return a cursor, such as `find` and
    /// `aggregate`. The driver manages batches and cursor cleanup.
    ///
    /// # Errors
    /// [`BackendError`] when the server rejects the command or the response
    /// does not contain a cursor.
    pub async fn raw_cursor_command(&self, command: Document) -> Res<::mongodb::Cursor<Document>> {
        let run = self.db.run_cursor_command(command);
        let run = match self.db.selection_criteria() {
            Some(criteria) => run.selection_criteria(criteria.clone()),
            None => run,
        };
        run.await.map_err(|e| map_error(&e).into())
    }

    /// Create a unique index on `column` of `collection`, so duplicate
    /// values fail with [`BackendError::Constraint`] like a SQL unique
    /// constraint. MongoDB enforces uniqueness only for `_id` otherwise.
    ///
    /// # Errors
    /// [`BackendError`] when the index cannot be created.
    pub async fn create_unique_index(&self, collection: &str, column: &str) -> Res<()> {
        let field = if column == self.keys.pk(collection) {
            "_id"
        } else {
            column
        };
        let index = ::mongodb::IndexModel::builder()
            .keys(doc! { field: 1_i32 })
            .options(
                ::mongodb::options::IndexOptions::builder()
                    .unique(true)
                    .build(),
            )
            .build();
        self.db
            .collection::<Document>(collection)
            .create_index(index)
            .await
            .map_err(|e| OrmError::from(map_error(&e)))?;
        Ok(())
    }

    async fn run_fetch(
        &self,
        plan: &QueryPlan,
        session: Option<&mut ClientSession>,
        sink: &mut dyn RowSink,
    ) -> Res<()> {
        let compiled = compile_query(plan, &self.keys)?;
        self.io(session).query(compiled, sink).await
    }

    async fn run_execute(
        &self,
        plan: &WritePlan,
        session: Option<&mut ClientSession>,
    ) -> Res<ExecResult> {
        let compiled = compile_write(plan, &self.keys)?;
        self.io(session).write(compiled).await
    }

    fn io<'a>(&'a self, session: Option<&'a mut ClientSession>) -> Io<'a> {
        Io {
            db: &self.db,
            key_blocks: &self.key_blocks,
            // Sessions (transactions) always use the driver.
            #[cfg(feature = "mongodb-native")]
            native: self.native.active().filter(|_| session.is_none()),
            session,
        }
    }
}

/// A connected backend, or why it could not connect.
#[cfg(feature = "mongodb-native")]
type Connected = Result<MongoBackend, BackendError>;

fn raw_unsupported() -> OrmError {
    let kind = BackendKind::MongoDb;
    BackendCapabilityError::from_feature(kind, Feature::RawSql).into()
}

#[async_trait]
impl Executor for MongoBackend {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::mongodb()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Res<QueryResult> {
        let mut rows = Collect::default();
        self.run_fetch(plan, None, &mut rows).await?;
        Ok(QueryResult { rows: rows.rows })
    }

    /// Decodes each document straight from the driver's reply.
    async fn fetch_each(&self, plan: &QueryPlan, sink: &mut dyn RowSink) -> Res<()> {
        self.run_fetch(plan, None, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Res<ExecResult> {
        self.run_execute(plan, None).await
    }

    fn mongo_database_name(&self) -> Option<&str> {
        Some(self.db.name())
    }

    async fn mongo_command(&self, command: Document, admin: bool) -> Res<Document> {
        let db = if admin {
            self.client.database("admin")
        } else {
            self.db.clone()
        };
        let reply = db
            .run_command(command)
            .selection_criteria(SelectionCriteria::ReadPreference(ReadPreference::Primary))
            .await
            .map_err(|error| db_err(&error))?;
        // runCommand checks top-level `ok`. Write commands can also return
        // acknowledged command replies containing write or concern failures.
        check_command_writes(&reply)?;
        Ok(reply)
    }

    async fn mongo_query(&self, command: Document) -> Res<Vec<Document>> {
        let mut cursor = self
            .db
            .run_cursor_command(command)
            .selection_criteria(SelectionCriteria::ReadPreference(ReadPreference::Primary))
            .await
            .map_err(|error| db_err(&error))?;
        let mut documents = Vec::new();
        while cursor.advance().await.map_err(|error| db_err(&error))? {
            documents.push(
                cursor
                    .deserialize_current()
                    .map_err(|error| db_err(&error))?,
            );
        }
        Ok(documents)
    }

    async fn fetch_raw(&self, _sql: &str, _params: Vec<Value>) -> Res<QueryResult> {
        Err(raw_unsupported())
    }

    async fn execute_raw(&self, _sql: &str, _params: Vec<Value>) -> Res<u64> {
        Err(raw_unsupported())
    }

    async fn execute_script(&self, _sql: &str) -> Res<()> {
        Err(raw_unsupported())
    }
}

#[async_trait]
impl Backend for MongoBackend {
    async fn begin(&self, isolation: Option<IsolationLevel>) -> Res<Box<dyn Transaction>> {
        if let Some(level) = isolation {
            self.capabilities().require(Feature::Isolation(level))?;
        }
        let mut session = self
            .client
            .start_session()
            .await
            .map_err(|e| OrmError::from(map_error(&e)))?;
        session
            .start_transaction()
            .await
            .map_err(|e| OrmError::from(map_error(&e)))?;
        Ok(Box::new(MongoTransaction {
            backend: self.clone(),
            session: Mutex::new(Some(session)),
        }))
    }
}

/// An open MongoDB transaction. Dropped without commit, the driver aborts it.
struct MongoTransaction {
    backend: MongoBackend,
    session: Mutex<Option<ClientSession>>,
}

impl MongoTransaction {
    async fn take(&self) -> Result<ClientSession, QueryError> {
        self.session
            .lock()
            .await
            .take()
            .ok_or(QueryError::TransactionClosed)
    }
}

#[async_trait]
impl Executor for MongoTransaction {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::mongodb()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Res<QueryResult> {
        let mut rows = Collect::default();
        self.fetch_each(plan, &mut rows).await?;
        Ok(QueryResult { rows: rows.rows })
    }

    /// Decodes each document straight from the driver's reply.
    async fn fetch_each(&self, plan: &QueryPlan, sink: &mut dyn RowSink) -> Res<()> {
        // MongoDB prohibits $unionWith inside transactions.
        if plan.required_features().contains(&Feature::SetOperations) {
            return Err(BackendCapabilityError::from_feature(
                BackendKind::MongoDb,
                Feature::SetOperations,
            )
            .into());
        }
        // Compile before locking: unsupported plans fail without I/O.
        let compiled = compile_query(plan, &self.backend.keys)?;
        let mut guard = self.session.lock().await;
        let session = guard.as_mut().ok_or(QueryError::TransactionClosed)?;
        self.backend.io(Some(session)).query(compiled, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Res<ExecResult> {
        let compiled = compile_write(plan, &self.backend.keys)?;
        let mut guard = self.session.lock().await;
        let session = guard.as_mut().ok_or(QueryError::TransactionClosed)?;
        self.backend.io(Some(session)).write(compiled).await
    }

    async fn fetch_raw(&self, _sql: &str, _params: Vec<Value>) -> Res<QueryResult> {
        Err(raw_unsupported())
    }

    async fn execute_raw(&self, _sql: &str, _params: Vec<Value>) -> Res<u64> {
        Err(raw_unsupported())
    }

    async fn execute_script(&self, _sql: &str) -> Res<()> {
        Err(raw_unsupported())
    }
}

#[async_trait]
impl Transaction for MongoTransaction {
    async fn commit(&self) -> Res<()> {
        let mut session = self.take().await?;
        session
            .commit_transaction()
            .await
            .map_err(|e| map_error(&e).into())
    }

    async fn rollback(&self) -> Res<()> {
        let mut session = self.take().await?;
        session
            .abort_transaction()
            .await
            .map_err(|e| map_error(&e).into())
    }
}

/// Classify a driver error. Duplicate-key and validation failures are
/// constraint violations; connection-level failures are connection errors.
pub(super) fn map_error(e: &DriverError) -> BackendError {
    let message = e.to_string();
    if matches!(e.kind.as_ref(), ErrorKind::Command(command) if matches!(command.code, 11000 | 121))
        || message.contains("E11000")
        || message.contains("code: 11000")
        || message.contains("code: 121")
    {
        return BackendError::Constraint(message);
    }
    match e.kind.as_ref() {
        ErrorKind::ServerSelection { .. }
        | ErrorKind::Io(_)
        | ErrorKind::DnsResolve { .. }
        | ErrorKind::Authentication { .. } => BackendError::Connection(message),
        _ => BackendError::Database(message),
    }
}

fn check_command_writes(reply: &Document) -> Res<()> {
    if let Ok(error) = reply.get_document("writeConcernError") {
        return Err(BackendError::Database(format!(
            "MongoDB write concern failed: \
                {error}"
        ))
        .into());
    }
    if let Ok(errors) = reply.get_array("writeErrors")
        && let Some(error) = errors.first().and_then(Bson::as_document)
    {
        let msg = error
            .get_str("errmsg")
            .unwrap_or("MongoDB write command failed");
        return Err(match error.get_i32("code") {
            Ok(11000) => BackendError::Constraint(format!("E11000: {msg}")).into(),
            Ok(121) => BackendError::Constraint(msg.to_owned()).into(),
            _ => BackendError::Database(msg.to_owned()).into(),
        });
    }
    Ok(())
}

fn db_err(e: &DriverError) -> OrmError {
    map_error(e).into()
}

/// Database access for one statement, on a session or the implicit one.
struct Io<'a> {
    db: &'a Database,
    key_blocks: &'a KeyAllocator,
    /// The native path, when active and there is no session.
    #[cfg(feature = "mongodb-native")]
    native: Option<&'a Native>,
    session: Option<&'a mut ClientSession>,
}

impl Io<'_> {
    fn coll(&self, name: &str) -> Collection<Document> {
        self.db.collection(name)
    }

    fn session(&mut self) -> Option<&mut ClientSession> {
        self.session.as_deref_mut()
    }

    /// Run `read` on `collection`, handing each document to `each` as it
    /// is read.
    ///
    /// On the native path, a read that fails before any document reached
    /// `each` with a connection error or a "not primary" reply (or that the
    /// native pool cannot serve right now) runs once more on the driver,
    /// which selects the server itself.
    async fn each<F>(
        &mut self,
        collection: &str,
        read: Read,
        primary_only: bool,
        mut each: F,
    ) -> Res<()>
    where
        F: FnMut(&RawDocument) -> Res<()> + Send,
    {
        #[cfg(feature = "mongodb-native")]
        if let Some(native) = self.native {
            let mut delivered = false;
            match native
                .read(collection, &read, primary_only, &mut each, &mut delivered)
                .await
            {
                Ok(()) => return Ok(()),
                Err(e) if !delivered && e.use_driver() => {}
                Err(e) => return Err(e.into_orm()),
            }
        }
        let coll = if primary_only {
            let options = CollectionOptions::builder()
                .selection_criteria(SelectionCriteria::ReadPreference(ReadPreference::Primary))
                .build();
            self.db.collection_with_options(collection, options)
        } else {
            self.coll(collection)
        };
        match self.session() {
            Some(session) => {
                let mut cursor = match read {
                    Read::Find(find) => {
                        let (filter, options) = find.into_command();
                        let find = coll.find(filter).with_options(options);
                        find.session(&mut *session).await
                    }
                    Read::Pipeline(pipeline) => {
                        coll.aggregate(pipeline).session(&mut *session).await
                    }
                }
                .map_err(|e| db_err(&e))?;
                while cursor.advance(session).await.map_err(|e| db_err(&e))? {
                    each(cursor.current())?;
                }
            }
            None => {
                let mut cursor = match read {
                    Read::Find(find) => {
                        let (filter, options) = find.into_command();
                        coll.find(filter).with_options(options).await
                    }
                    Read::Pipeline(pipeline) => coll.aggregate(pipeline).await,
                }
                .map_err(|e| db_err(&e))?;
                while cursor.advance().await.map_err(|e| db_err(&e))? {
                    each(cursor.current())?;
                }
            }
        }
        Ok(())
    }

    /// Where generated keys are reserved.
    fn counters(&self) -> Counters<'_> {
        Counters {
            db: self.db,
            #[cfg(feature = "mongodb-native")]
            native: self.native,
        }
    }

    async fn insert_many(&mut self, collection: &str, docs: &[Document]) -> Res<()> {
        #[cfg(feature = "mongodb-native")]
        {
            let native = self.native;
            if let Some(done) = try_write(native, |n| n.insert(collection, docs)).await {
                return done.map(|_| ());
            }
        }
        let coll = self.coll(collection);
        match self.session() {
            Some(session) => coll.insert_many(docs).session(session).await,
            None => coll.insert_many(docs).await,
        }
        .map(|_| ())
        .map_err(|e| db_err(&e))
    }

    async fn update_many(
        &mut self,
        collection: &str,
        filter: Document,
        update: UpdateSpec,
    ) -> Res<u64> {
        #[cfg(feature = "mongodb-native")]
        {
            let native = try_write(self.native, |n| n.update(collection, &filter, &update));
            if let Some(done) = native.await {
                return done;
            }
        }
        let coll = self.coll(collection);
        let result = match (update, self.session()) {
            (UpdateSpec::Set(doc), Some(s)) => coll.update_many(filter, doc).session(s).await,
            (UpdateSpec::Set(doc), None) => coll.update_many(filter, doc).await,
            (UpdateSpec::Pipeline(p), Some(s)) => coll.update_many(filter, p).session(s).await,
            (UpdateSpec::Pipeline(p), None) => coll.update_many(filter, p).await,
        };
        result.map(|r| r.matched_count).map_err(|e| db_err(&e))
    }

    async fn delete_many(&mut self, collection: &str, filter: Document) -> Res<u64> {
        #[cfg(feature = "mongodb-native")]
        {
            let native = try_write(self.native, |n| n.delete(collection, &filter));
            if let Some(done) = native.await {
                return done;
            }
        }
        let coll = self.coll(collection);
        match self.session() {
            Some(session) => coll.delete_many(filter).session(session).await,
            None => coll.delete_many(filter).await,
        }
        .map(|r| r.deleted_count)
        .map_err(|e| db_err(&e))
    }

    async fn query(&mut self, compiled: CompiledQuery, sink: &mut dyn RowSink) -> Res<()> {
        let CompiledQuery {
            collection,
            read,
            columns,
            pk,
            empty_row,
        } = compiled;
        let mut decoder = match &read {
            Read::Find(_) => Decoder::new(columns, pk),
            Read::Pipeline(_) => Decoder::for_pipeline(columns, pk),
        };
        let mut seen = false;
        self.each(&collection, read, false, |doc| {
            seen = true;
            Ok(decoder.push(doc, sink)?)
        })
        .await?;
        if !seen && let Some(values) = empty_row {
            decoder.push_values(values, sink)?;
        }
        Ok(())
    }

    async fn write(&mut self, compiled: CompiledWrite) -> Res<ExecResult> {
        match compiled {
            CompiledWrite::Insert(p) => self.insert(p).await,
            CompiledWrite::Update(p) => self.update(p).await,
            CompiledWrite::Delete(p) => self.delete(p).await,
        }
    }

    async fn insert(&mut self, plan: CompiledInsert) -> Res<ExecResult> {
        let CompiledInsert {
            collection,
            pk,
            docs,
            returning,
        } = plan;
        if docs.is_empty() {
            return Ok(ExecResult::default());
        }
        let missing = docs.iter().filter(|d| !d.contains_key("_id")).count();
        let mut next = if missing > 0 {
            self.key_blocks
                .reserve(self.counters(), &collection, missing)
                .await?
        } else {
            0
        };
        let docs: Vec<Document> = docs
            .into_iter()
            .map(|doc| {
                if doc.contains_key("_id") {
                    return doc;
                }
                // `_id` first, as MongoDB stores it.
                let mut with_id = doc! { "_id": next };
                next += 1;
                with_id.extend(doc);
                with_id
            })
            .collect();
        self.insert_many(&collection, &docs).await?;
        let mut result = ExecResult {
            rows_affected: docs.len() as u64,
            returning: Vec::new(),
        };
        if !returning.is_empty() {
            // Echo what was stored (values as BSON holds them).
            let header: Arc<[String]> = returning.into();
            result.returning = docs
                .into_iter()
                .map(|d| doc_to_row(d, &header, &pk))
                .collect::<Result<_, _>>()?;
        }
        Ok(result)
    }

    async fn update(&mut self, plan: CompiledUpdate) -> Res<ExecResult> {
        let CompiledUpdate {
            collection,
            pk,
            filter,
            update,
            returning,
        } = plan;
        if returning.is_empty() {
            let matched = self.update_many(&collection, filter, update).await?;
            return Ok(ExecResult {
                rows_affected: matched,
                returning: Vec::new(),
            });
        }
        // Pin the rows first, so the read-back is not re-matched against
        // the updated values.
        let ids = self.matching_ids(&collection, filter).await?;
        if ids.is_empty() {
            return Ok(ExecResult::default());
        }
        let by_id = doc! { "_id": { "$in": ids } };
        let matched = self.update_many(&collection, by_id.clone(), update).await?;
        let mut rows = Collect::default();
        let mut decoder = Decoder::new(returning, pk);
        self.each(&collection, find_read(by_id, None), true, |doc| {
            Ok(decoder.push(doc, &mut rows)?)
        })
        .await?;
        Ok(ExecResult {
            rows_affected: matched,
            returning: rows.rows,
        })
    }

    async fn delete(&mut self, plan: CompiledDelete) -> Res<ExecResult> {
        let CompiledDelete {
            collection,
            pk,
            filter,
            returning,
        } = plan;
        if returning.is_empty() {
            let deleted = self.delete_many(&collection, filter).await?;
            return Ok(ExecResult {
                rows_affected: deleted,
                returning: Vec::new(),
            });
        }
        // Read the rows before deleting them, keeping their keys.
        let mut ids = Vec::new();
        let mut rows = Collect::default();
        let mut decoder = Decoder::new(returning, pk);
        self.each(&collection, find_read(filter, None), true, |doc| {
            ids.extend(raw_id(doc)?);
            Ok(decoder.push(doc, &mut rows)?)
        })
        .await?;
        if ids.is_empty() {
            return Ok(ExecResult::default());
        }
        let deleted = self
            .delete_many(&collection, doc! { "_id": { "$in": ids } })
            .await?;
        Ok(ExecResult {
            rows_affected: deleted,
            returning: rows.rows,
        })
    }

    async fn matching_ids(&mut self, collection: &str, filter: Document) -> Res<Vec<Bson>> {
        let mut ids = Vec::new();
        let read = find_read(filter, Some(doc! { "_id": 1_i32 }));
        self.each(collection, read, true, |doc| {
            ids.extend(raw_id(doc)?);
            Ok(())
        })
        .await?;
        Ok(ids)
    }
}

/// A plain `find` of `filter`, returning `projection` (whole documents
/// when `None`).
fn find_read(filter: Document, projection: Option<Document>) -> Read {
    Read::Find(Box::new(FindQuery {
        filter,
        projection,
        ..FindQuery::default()
    }))
}
