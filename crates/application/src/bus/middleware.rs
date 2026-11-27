//! Middlewares of the buses: `tracing` → `validation` → `transaction` (commands only) → handler.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::BoxFuture;
use tracing::Instrument;

use crate::error::AppError;

/// Type-erased output of a handler, travelling through the middleware chain.
pub type ErasedOutput = Box<dyn Any + Send>;

/// The rest of the chain. Call it at most once.
pub type Next<'a> = Box<dyn FnOnce() -> BoxFuture<'a, Result<ErasedOutput, AppError>> + Send + 'a>;

/// Whether the message is a command or a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Command,
    Query,
}

/// What a middleware knows about the message being dispatched.
#[derive(Debug, Clone)]
pub struct MessageInfo {
    pub name: &'static str,
    pub kind: MessageKind,
    /// Only meaningful for commands.
    pub transactional: bool,
    /// Result of `Command::validate` / `Query::validate`, computed before the chain runs.
    pub validation: Result<(), AppError>,
}

/// A step of the dispatch pipeline.
pub trait Middleware: Send + Sync {
    fn handle<'a>(
        &'a self,
        info: &'a MessageInfo,
        next: Next<'a>,
    ) -> BoxFuture<'a, Result<ErasedOutput, AppError>>;
}

pub(crate) fn run_chain<'a>(
    middlewares: &'a [Arc<dyn Middleware>],
    info: &'a MessageInfo,
    terminal: Next<'a>,
) -> BoxFuture<'a, Result<ErasedOutput, AppError>> {
    match middlewares.split_first() {
        None => terminal(),
        Some((first, rest)) => {
            first.handle(info, Box::new(move || run_chain(rest, info, terminal)))
        }
    }
}

/// Opens a span per message and logs failures.
#[derive(Debug, Clone, Copy, Default)]
pub struct TracingMiddleware;

impl Middleware for TracingMiddleware {
    fn handle<'a>(
        &'a self,
        info: &'a MessageInfo,
        next: Next<'a>,
    ) -> BoxFuture<'a, Result<ErasedOutput, AppError>> {
        let span = tracing::info_span!("dispatch", message = info.name, kind = ?info.kind);
        Box::pin(
            async move {
                let result = next().await;
                match &result {
                    Ok(_) => tracing::debug!("handled"),
                    Err(e) => tracing::warn!(code = e.code(), error = %e, "failed"),
                }
                result
            }
            .instrument(span),
        )
    }
}

/// Rejects messages whose `validate()` failed, before any I/O.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidationMiddleware;

impl Middleware for ValidationMiddleware {
    fn handle<'a>(
        &'a self,
        info: &'a MessageInfo,
        next: Next<'a>,
    ) -> BoxFuture<'a, Result<ErasedOutput, AppError>> {
        match &info.validation {
            Ok(()) => next(),
            Err(e) => {
                let e = e.clone();
                Box::pin(async move { Err(e) })
            }
        }
    }
}

/// Port: runs a unit of work inside one write transaction. The infrastructure binds the
/// transaction to the future (e.g. with a task-local) so every repository call made by the
/// handler joins it; it commits on `Ok` and rolls back on `Err`.
#[async_trait]
pub trait TransactionScope: Send + Sync {
    async fn run<'a>(
        &'a self,
        work: BoxFuture<'a, Result<ErasedOutput, AppError>>,
    ) -> Result<ErasedOutput, AppError>;
}

/// A [`TransactionScope`] that does nothing (each repository call is atomic on its own).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTransaction;

#[async_trait]
impl TransactionScope for NoTransaction {
    async fn run<'a>(
        &'a self,
        work: BoxFuture<'a, Result<ErasedOutput, AppError>>,
    ) -> Result<ErasedOutput, AppError> {
        work.await
    }
}

/// Wraps transactional commands in a [`TransactionScope`]. Queries pass through.
#[derive(Clone)]
pub struct TransactionMiddleware {
    scope: Arc<dyn TransactionScope>,
}

impl TransactionMiddleware {
    pub fn new(scope: Arc<dyn TransactionScope>) -> Self {
        Self { scope }
    }
}

impl Middleware for TransactionMiddleware {
    fn handle<'a>(
        &'a self,
        info: &'a MessageInfo,
        next: Next<'a>,
    ) -> BoxFuture<'a, Result<ErasedOutput, AppError>> {
        if info.kind == MessageKind::Command && info.transactional {
            self.scope.run(next())
        } else {
            next()
        }
    }
}
