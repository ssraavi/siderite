//! The native data path (feature `mongodb-native`): reads and writes sent
//! as `OP_MSG` messages on a small connection pool of the backend's own,
//! bypassing the driver's per-operation server selection, implicit session
//! and pool hand-off. See the "Native data path" section of the
//! [module docs](crate::mongodb) for what it covers.

mod auth;
mod conn;
mod cursor;
mod pool;
mod session;
mod tls;
mod wire;
mod write;

use super::compile::Read;
use super::exec::map_error;
use ::mongodb::bson::raw::RawDocument;
use ::mongodb::bson::{Document, serialize_to_document};
use ::mongodb::error::{CommandError, Error as DriverError, ErrorKind};
use ::mongodb::options::SelectionCriteria as Selection;
use ::mongodb::options::WriteConcern;
use ::mongodb::options::{Acknowledgment, ClientOptions, ReadPreference, ServerAddress, Tls};
use conn::{Address, ConnSpec};
use pool::{Checkout, Pool, PoolSpec};
use session::SessionPool;
use siderite_orm::{BackendError, OrmError};
use std::sync::Arc;
use std::time::Duration;

/// The driver's default `maxPoolSize`.
const DEFAULT_MAX_CONNECTIONS: usize = 10;
/// The driver's default `connectTimeoutMS`.
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Wait for a free native connection when the URL sets no
/// `waitQueueTimeoutMS` (the driver's default server selection timeout).
const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
/// The driver's default `serverSelectionTimeoutMS`: how long a retried
/// write waits for a primary.
const DEFAULT_SELECTION_TIMEOUT: Duration = Duration::from_secs(30);

/// Which path a [`MongoBackend`](super::MongoBackend) sends its reads on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DataPath {
    /// Everything goes through the `mongodb` driver.
    Driver,
    /// Reads and writes outside transactions use the native `OP_MSG` pool;
    /// everything else uses the driver.
    Native,
}

/// Settings of the native data path; unset fields come from the URL.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct NativeOptions {
    /// Connections in the native pool (default: the URL's `maxPoolSize`,
    /// else 10 like the driver). They are opened on demand, in addition to
    /// the driver's own pool.
    pub max_connections: Option<usize>,
    /// How long a read waits for a free connection before failing with
    /// [`BackendError::Connection`] (default: the URL's
    /// `waitQueueTimeoutMS`, else 30 s).
    pub wait_timeout: Option<Duration>,
    /// At most this many documents per native `insert` command (default
    /// and upper bound: the server's `maxWriteBatchSize`, 100 000 on
    /// current servers). Larger inserts are split into several commands,
    /// in order, as they are when they exceed the message size limit.
    pub max_write_batch_size: Option<usize>,
}

impl NativeOptions {
    /// Set [`max_connections`](Self::max_connections).
    #[must_use]
    pub fn max_connections(mut self, n: usize) -> Self {
        self.max_connections = Some(n);
        self
    }

    /// Set [`wait_timeout`](Self::wait_timeout).
    #[must_use]
    pub fn wait_timeout(mut self, wait: Duration) -> Self {
        self.wait_timeout = Some(wait);
        self
    }

    /// Set [`max_write_batch_size`](Self::max_write_batch_size).
    #[must_use]
    pub fn max_write_batch_size(mut self, n: usize) -> Self {
        self.max_write_batch_size = Some(n);
        self
    }
}

/// Whether a backend uses the native path.
#[derive(Clone, Default)]
pub(super) enum NativeState {
    /// Not requested.
    #[default]
    Off,
    /// In use.
    Active(Arc<Native>),
    /// Requested, but the deployment or URL does not qualify.
    Ineligible(Arc<str>),
}

impl std::fmt::Debug for NativeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => f.write_str("Off"),
            Self::Active(native) => f
                .debug_struct("Active")
                .field("primary", &native.pool.primary().map(primary))
                .field("max_connections", &native.pool.max_connections())
                .field("writes", &native.writes.enabled)
                .finish(),
            Self::Ineligible(why) => write!(f, "Ineligible({why:?})"),
        }
    }
}

impl NativeState {
    /// Decide once, at connect, whether `url` can use the native path for
    /// database `db`, and open its pool if so.
    pub(super) async fn connect(
        parsed: &ClientOptions,
        wait_timeout: Option<Duration>,
        db: &::mongodb::Database,
        options: &NativeOptions,
    ) -> Self {
        match Native::connect(parsed, wait_timeout, db, options).await {
            Ok(native) => Self::Active(Arc::new(native)),
            Err(why) => Self::Ineligible(why.into()),
        }
    }

    pub(super) fn data_path(&self) -> DataPath {
        match self {
            Self::Active(_) => DataPath::Native,
            Self::Off | Self::Ineligible(_) => DataPath::Driver,
        }
    }

    pub(super) fn ineligibility(&self) -> Option<&str> {
        match self {
            Self::Ineligible(why) => Some(why),
            Self::Off | Self::Active(_) => None,
        }
    }

    pub(super) fn active(&self) -> Option<&Native> {
        match self {
            Self::Active(native) => Some(native),
            Self::Off | Self::Ineligible(_) => None,
        }
    }
}

/// An open native path: the pool and what every command carries.
pub(super) struct Native {
    pool: Arc<Pool>,
    db: String,
    read_concern: Option<Document>,
    read_preference: Option<Document>,
    writes: WriteSpec,
    sessions: SessionPool,
}

/// How native writes run.
#[derive(Debug)]
struct WriteSpec {
    /// Writes use the native path (not with an unacknowledged write
    /// concern, which the driver rejects).
    enabled: bool,
    /// The database's write concern as the driver sends it (`None` when
    /// the driver sends none).
    write_concern: Option<Document>,
    /// Retryable writes, unless the URL says `retryWrites=false`.
    retry_writes: bool,
    /// How long a retry waits for a primary.
    selection_timeout: Duration,
    max_write_batch: Option<usize>,
}

impl WriteSpec {
    fn new(
        parsed: &ClientOptions,
        concern: Option<&WriteConcern>,
        options: &NativeOptions,
    ) -> Result<Self, String> {
        let unacknowledged = concern
            .is_some_and(|wc| wc.w == Some(Acknowledgment::Nodes(0)) && wc.journal != Some(true));
        let write_concern = concern
            .map(serialize_to_document)
            .transpose()
            .map_err(|e| e.to_string())?
            .filter(|doc| !doc.is_empty());
        Ok(Self {
            enabled: !unacknowledged,
            write_concern,
            retry_writes: parsed.retry_writes != Some(false),
            selection_timeout: parsed
                .server_selection_timeout
                .filter(|d| !d.is_zero())
                .unwrap_or(DEFAULT_SELECTION_TIMEOUT),
            max_write_batch: options.max_write_batch_size.filter(|n| *n > 0),
        })
    }
}

impl Native {
    async fn connect(
        parsed: &ClientOptions,
        wait_timeout: Option<Duration>,
        db: &::mongodb::Database,
        options: &NativeOptions,
    ) -> Result<Self, String> {
        let spec = pool_spec(parsed, wait_timeout, options)?;
        let read_preference = router_preference(db.selection_criteria())?
            .map(serialize_to_document)
            .transpose()
            .map_err(|e| e.to_string())?;
        let read_concern = db
            .read_concern()
            .map(serialize_to_document)
            .transpose()
            .map_err(|e| e.to_string())?;
        let writes = WriteSpec::new(parsed, db.write_concern(), options)?;
        let pool = Pool::connect(spec).await?;
        Ok(Self {
            pool: Arc::new(pool),
            db: db.name().to_owned(),
            read_concern,
            read_preference,
            writes,
            sessions: SessionPool::default(),
        })
    }

    /// Whether writes take the native path.
    pub(super) fn writes(&self) -> bool {
        self.writes.enabled
    }

    /// Run `read` on `collection`, handing each document to `each`;
    /// `delivered` turns true once `each` has seen a document.
    pub(super) async fn read<F>(
        &self,
        collection: &str,
        read: &Read,
        primary_only: bool,
        each: &mut F,
        delivered: &mut bool,
    ) -> Result<(), NativeError>
    where
        F: FnMut(&RawDocument) -> Result<(), OrmError>,
    {
        let preference = self.read_preference.as_ref();
        let target = cursor::Target {
            db: &self.db,
            collection,
            read_concern: self.read_concern.as_ref(),
            read_preference: preference.filter(|_| !primary_only),
        };
        cursor::run(&self.pool, &target, read, each, delivered).await
    }
}

/// Run `write` on the native path when it takes writes: `None` when the
/// driver should run the write (no native path, writes not native, or the
/// native pool could not start it and sent nothing).
pub(super) async fn try_write<'a, T, F, Fut>(
    native: Option<&'a Native>,
    write: F,
) -> Option<Result<T, OrmError>>
where
    F: FnOnce(&'a Native) -> Fut,
    Fut: Future<Output = Result<T, NativeError>>,
{
    let native = native.filter(|n| n.writes())?;
    match write(native).await {
        Ok(done) => Some(Ok(done)),
        Err(e) if e.unsent() => None,
        Err(e) => Some(Err(e.into_orm())),
    }
}

/// Check that the URL qualifies and build the pool settings.
fn pool_spec(
    parsed: &ClientOptions,
    wait_timeout: Option<Duration>,
    options: &NativeOptions,
) -> Result<PoolSpec, String> {
    let seeds = parsed
        .hosts
        .iter()
        .map(|host| match host {
            ServerAddress::Tcp { host, port } => Ok(Address {
                host: host.clone(),
                port: port.unwrap_or(27017),
            }),
            _ => Err("only TCP hosts are supported".to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let selection = parsed.selection_criteria.as_ref();
    Ok(PoolSpec {
        seeds,
        follow_members: parsed.direct_connection != Some(true)
            && parsed.load_balanced != Some(true),
        set_name: parsed.repl_set_name.clone(),
        max_connections: options
            .max_connections
            .or_else(|| parsed.max_pool_size.and_then(as_usize))
            .filter(|n| *n > 0)
            .unwrap_or(DEFAULT_MAX_CONNECTIONS),
        wait_timeout: options
            .wait_timeout
            .or(wait_timeout)
            .filter(|d| !d.is_zero())
            .unwrap_or(DEFAULT_WAIT_TIMEOUT),
        connect: ConnSpec {
            connect_timeout: parsed
                .connect_timeout
                .filter(|d| !d.is_zero())
                .unwrap_or(DEFAULT_CONNECT_TIMEOUT),
            app_name: parsed.app_name.clone(),
            tls: match &parsed.tls {
                Some(Tls::Enabled(options)) => Some(tls::connector(options)?),
                _ => None,
            },
            api_fields: parsed
                .server_api
                .as_ref()
                .map_or_else(
                    || Ok::<_, ::mongodb::bson::error::Error>(Vec::new()),
                    |api| {
                        let bytes = ::mongodb::bson::serialize_to_vec(api)?;
                        Ok(bytes[4..bytes.len() - 1].to_vec())
                    },
                )
                .map_err(|error| error.to_string())?
                .into(),
            load_balanced: parsed.load_balanced == Some(true),
            router_only: router_preference(selection)?.is_some(),
            auth: parsed
                .credential
                .as_ref()
                .map(auth::Scram::new)
                .transpose()?
                .map(Arc::new),
        },
    })
}

fn as_usize(n: u32) -> Option<usize> {
    usize::try_from(n).ok()
}

fn primary(address: conn::Address) -> String {
    address.to_string()
}

/// A preference mongos can apply to reads across its backing shards.
fn router_preference(criteria: Option<&Selection>) -> Result<Option<&ReadPreference>, String> {
    match criteria {
        None | Some(Selection::ReadPreference(ReadPreference::Primary)) => Ok(None),
        Some(Selection::ReadPreference(preference)) => Ok(Some(preference)),
        _ => Err("a server selection predicate requires the driver".into()),
    }
}

/// A millisecond option the driver parses but does not expose.
pub(super) fn url_millis(url: &str, key: &str) -> Option<Duration> {
    let (_, query) = url.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        k.eq_ignore_ascii_case(key)
            .then(|| v.parse().ok().map(Duration::from_millis))
            .flatten()
    })
}

/// A native read or write that did not complete.
#[derive(Debug)]
pub(super) enum NativeError {
    /// The native path cannot serve the request now (no primary known, or
    /// the command exceeds the size limits) and sent nothing; the driver
    /// should.
    Unavailable(String),
    /// A write failed after it may have reached the server, for a reason of
    /// the native path's own (no primary for its retry).
    Lost(String),
    /// A write's `writeErrors` / `writeConcernError`, as the driver
    /// reports them.
    Write(Box<ErrorKind>),
    /// No connection became free in time.
    Timeout(Duration),
    /// The connection failed (and was closed).
    Network(std::io::Error),
    /// The server answered `ok: 0`; `true` when the error means the
    /// server is no longer a usable primary.
    Command(CommandError, bool),
    /// An `ok: 0` reply without an error code.
    Server(String),
    /// The row sink failed.
    Orm(OrmError),
}

impl From<Checkout> for NativeError {
    fn from(e: Checkout) -> Self {
        match e {
            Checkout::Unavailable(why) => Self::Unavailable(why),
            Checkout::Timeout(wait) => Self::Timeout(wait),
        }
    }
}

impl From<std::io::Error> for NativeError {
    fn from(e: std::io::Error) -> Self {
        Self::Network(e)
    }
}

impl NativeError {
    /// Whether the driver should run the read instead (only valid while no
    /// document was delivered).
    pub(super) fn use_driver(&self) -> bool {
        matches!(
            self,
            Self::Unavailable(_) | Self::Network(_) | Self::Command(_, true)
        )
    }

    /// Whether a write failed before anything was sent, so the driver may
    /// run it instead.
    pub(super) fn unsent(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }

    /// The error a caller sees, classified as the driver path classifies
    /// the same failure ([`map_error`]).
    pub(super) fn into_orm(self) -> OrmError {
        match self {
            Self::Unavailable(why) => {
                let why = format!("native MongoDB path unavailable: {why}");
                BackendError::Connection(why).into()
            }
            Self::Lost(why) => {
                let why = format!("native MongoDB write failed: {why}");
                BackendError::Connection(why).into()
            }
            Self::Write(kind) => map_error(&DriverError::from(*kind)).into(),
            Self::Timeout(wait) => BackendError::Connection(format!(
                "no native MongoDB connection became free within {wait:?}"
            ))
            .into(),
            Self::Network(e) => map_error(&DriverError::from(e)).into(),
            Self::Command(e, _) => {
                let e = DriverError::from(ErrorKind::Command(e));
                map_error(&e).into()
            }
            Self::Server(message) => BackendError::Database(message).into(),
            Self::Orm(e) => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn spec(url: &str) -> Result<PoolSpec, String> {
        let parsed = ClientOptions::parse(url).await.unwrap();
        pool_spec(
            &parsed,
            url_millis(url, "waitQueueTimeoutMS"),
            &NativeOptions::default(),
        )
    }

    #[tokio::test]
    async fn eligibility_follows_the_url() {
        let url = concat!(
            "mongodb://a:1,b/?replicaSet=rs0&maxPoolSize=7",
            "&connectTimeoutMS=500&waitQueueTimeoutMS=250",
        );
        let ok = spec(url).await.unwrap();
        assert_eq!(ok.seeds.len(), 2);
        assert_eq!(ok.seeds[1].port, 27017);
        assert_eq!(ok.set_name.as_deref(), Some("rs0"));
        assert_eq!(ok.max_connections, 7);
        assert_eq!(ok.connect.connect_timeout, Duration::from_millis(500));
        assert_eq!(ok.wait_timeout, Duration::from_millis(250));
        assert!(ok.follow_members);
        let direct = spec("mongodb://a/?directConnection=true").await.unwrap();
        assert!(!direct.follow_members);
        let defaults = spec("mongodb://a").await.unwrap();
        assert_eq!(defaults.max_connections, DEFAULT_MAX_CONNECTIONS);
        assert_eq!(defaults.wait_timeout, DEFAULT_WAIT_TIMEOUT);
        assert_eq!(defaults.connect.connect_timeout, DEFAULT_CONNECT_TIMEOUT);
        let password_uri = spec("mongodb://u:p@a").await.unwrap();
        assert!(password_uri.connect.auth.is_some());
        assert!(
            spec("mongodb://a/?tls=true")
                .await
                .unwrap()
                .connect
                .tls
                .is_some()
        );
        assert!(
            spec("mongodb://a/?loadBalanced=true")
                .await
                .unwrap()
                .connect
                .load_balanced
        );
        let secondary = spec("mongodb://a/?readPreference=secondaryPreferred")
            .await
            .unwrap();
        assert!(secondary.connect.router_only);
        for url in [
            "mongodb://u:p@a/?authMechanism=SCRAM-SHA-1",
            "mongodb://a/?tls=true&tlsAllowInvalidCertificates=true",
        ] {
            assert!(spec(url).await.is_err(), "{url}");
        }
    }

    #[tokio::test]
    #[ignore = "run with scripts/test_tls.py disposable verified services"]
    async fn tls_certificate_contracts_native_socket() {
        let url = std::env::var("SIDERITE_TLS_MONGO").unwrap();
        let ca = std::env::var("SIDERITE_TLS_CA").unwrap();
        let wrong = std::env::var("SIDERITE_TLS_WRONG_CA").unwrap();
        for invalid in [
            url.replace("localhost", "127.0.0.1"),
            url.replace(&ca, &wrong),
        ] {
            let spec = spec(&invalid).await.unwrap();
            let result = conn::Conn::open(&spec.seeds[0], &spec.connect, None);
            assert!(matches!(
                result.await,
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData
            ));
        }
    }

    #[tokio::test]
    async fn stable_api_fields_are_written_after_the_command_name() {
        use ::mongodb::bson::{deserialize_from_slice, doc};
        use ::mongodb::options::{ServerApi, ServerApiVersion};

        let uri = "mongodb://localhost";
        let mut client = ClientOptions::parse(uri).await.unwrap();
        client.server_api = Some(
            ServerApi::builder()
                .version(ServerApiVersion::V1)
                .strict(true)
                .deprecation_errors(false)
                .build(),
        );
        let options = NativeOptions::default();
        let spec = pool_spec(&client, None, &options).unwrap();
        let mut bytes = Vec::new();
        let fields = &spec.connect.api_fields;
        let writer = wire::DocWriter::begin(&mut bytes);
        let mut writer = writer.with_api_fields(fields);
        writer.str("find", "items").unwrap();
        writer.finish().unwrap();
        let command: Document = deserialize_from_slice(&bytes).unwrap();
        assert_eq!(command.keys().next().map(String::as_str), Some("find"));
        assert_eq!(
            command,
            doc! {
                "find": "items",
                "apiVersion": "1",
                "apiStrict": true,
                "apiDeprecationErrors": false,
            }
        );
    }

    #[test]
    fn url_millis_is_case_insensitive() {
        let url = "mongodb://a/?x=1&waitqueuetimeoutms=40";
        assert_eq!(
            url_millis(url, "waitQueueTimeoutMS"),
            Some(Duration::from_millis(40))
        );
        assert_eq!(url_millis("mongodb://a", "waitQueueTimeoutMS"), None);
    }

    #[test]
    fn errors_classify_like_the_driver_path() {
        use ::mongodb::bson::{deserialize_from_document, doc};
        let duplicate: CommandError = deserialize_from_document(doc! {
            "code": 11000, "codeName": "DuplicateKey", "errmsg": "E11000",
        })
        .unwrap();
        assert!(matches!(
            NativeError::Command(duplicate, false).into_orm(),
            OrmError::Backend(BackendError::Constraint(_))
        ));
        let reset = std::io::ErrorKind::ConnectionReset;
        let io = std::io::Error::new(reset, "reset");
        assert!(NativeError::Network(io).use_driver());
        assert!(matches!(
            NativeError::Timeout(Duration::from_millis(1)).into_orm(),
            OrmError::Backend(BackendError::Connection(_))
        ));
        assert!(!NativeError::Timeout(Duration::from_millis(1)).use_driver());
    }
}
