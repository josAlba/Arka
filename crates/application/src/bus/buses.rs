//! Typed registries (`TypeId → handler`) with a middleware chain.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

use super::message::{Command, CommandHandler, Query, QueryHandler};
use super::middleware::{
    ErasedOutput, MessageInfo, MessageKind, Middleware, Next, NoTransaction, TracingMiddleware,
    TransactionMiddleware, TransactionScope, ValidationMiddleware, run_chain,
};
use crate::error::AppError;

type Registry = HashMap<TypeId, Box<dyn Any + Send + Sync>>;

/// The standard chain: tracing → validation → transaction.
fn default_middlewares(scope: Arc<dyn TransactionScope>) -> Vec<Arc<dyn Middleware>> {
    vec![
        Arc::new(TracingMiddleware),
        Arc::new(ValidationMiddleware),
        Arc::new(TransactionMiddleware::new(scope)),
    ]
}

fn downcast_output<T: 'static>(out: ErasedOutput, name: &'static str) -> Result<T, AppError> {
    out.downcast::<T>()
        .map(|b| *b)
        .map_err(|_| AppError::Internal(format!("{name}: unexpected output type")))
}

// --- Commands ------------------------------------------------------------------------------

/// Dispatches commands to their handlers.
pub struct CommandBus {
    handlers: Registry,
    middlewares: Vec<Arc<dyn Middleware>>,
}

/// Builder of a [`CommandBus`].
pub struct CommandBusBuilder {
    handlers: Registry,
    middlewares: Vec<Arc<dyn Middleware>>,
}

impl CommandBus {
    /// Empty builder with the default chain (tracing → validation → transaction).
    pub fn builder(scope: Arc<dyn TransactionScope>) -> CommandBusBuilder {
        CommandBusBuilder {
            handlers: Registry::new(),
            middlewares: default_middlewares(scope),
        }
    }

    /// Builder without transactions (tests, or a backend where every save is atomic).
    #[must_use]
    pub fn builder_without_transactions() -> CommandBusBuilder {
        Self::builder(Arc::new(NoTransaction))
    }

    pub async fn dispatch<C: Command>(&self, cmd: C) -> Result<C::Output, AppError> {
        let handler = self
            .handlers
            .get(&TypeId::of::<C>())
            .and_then(|h| h.downcast_ref::<Arc<dyn CommandHandler<C>>>())
            .cloned()
            .ok_or(AppError::NoHandler(C::NAME))?;
        let info = MessageInfo {
            name: C::NAME,
            kind: MessageKind::Command,
            transactional: C::TRANSACTIONAL,
            validation: cmd.validate(),
        };
        let terminal: Next<'_> = Box::new(move || {
            Box::pin(async move {
                handler
                    .handle(cmd)
                    .await
                    .map(|out| Box::new(out) as ErasedOutput)
            })
        });
        let out = run_chain(&self.middlewares, &info, terminal).await?;
        downcast_output(out, C::NAME)
    }

    #[must_use]
    pub fn has_handler<C: Command>(&self) -> bool {
        self.handlers.contains_key(&TypeId::of::<C>())
    }
}

impl CommandBusBuilder {
    /// Registers (or replaces) the handler of `C`.
    #[must_use]
    pub fn handler<C: Command>(mut self, handler: Arc<dyn CommandHandler<C>>) -> Self {
        self.handlers.insert(TypeId::of::<C>(), Box::new(handler));
        self
    }

    /// Appends a middleware after the default ones (closest to the handler).
    #[must_use]
    pub fn middleware(mut self, middleware: Arc<dyn Middleware>) -> Self {
        self.middlewares.push(middleware);
        self
    }

    #[must_use]
    pub fn build(self) -> CommandBus {
        CommandBus {
            handlers: self.handlers,
            middlewares: self.middlewares,
        }
    }
}

// --- Queries -------------------------------------------------------------------------------

/// Dispatches queries to their handlers.
pub struct QueryBus {
    handlers: Registry,
    middlewares: Vec<Arc<dyn Middleware>>,
}

/// Builder of a [`QueryBus`].
pub struct QueryBusBuilder {
    handlers: Registry,
    middlewares: Vec<Arc<dyn Middleware>>,
}

impl QueryBus {
    /// Empty builder with the default chain (tracing → validation; queries never open a
    /// transaction).
    #[must_use]
    pub fn builder() -> QueryBusBuilder {
        QueryBusBuilder {
            handlers: Registry::new(),
            middlewares: default_middlewares(Arc::new(NoTransaction)),
        }
    }

    pub async fn ask<Q: Query>(&self, query: Q) -> Result<Q::Output, AppError> {
        let handler = self
            .handlers
            .get(&TypeId::of::<Q>())
            .and_then(|h| h.downcast_ref::<Arc<dyn QueryHandler<Q>>>())
            .cloned()
            .ok_or(AppError::NoHandler(Q::NAME))?;
        let info = MessageInfo {
            name: Q::NAME,
            kind: MessageKind::Query,
            transactional: false,
            validation: query.validate(),
        };
        let terminal: Next<'_> = Box::new(move || {
            Box::pin(async move {
                handler
                    .handle(query)
                    .await
                    .map(|out| Box::new(out) as ErasedOutput)
            })
        });
        let out = run_chain(&self.middlewares, &info, terminal).await?;
        downcast_output(out, Q::NAME)
    }

    #[must_use]
    pub fn has_handler<Q: Query>(&self) -> bool {
        self.handlers.contains_key(&TypeId::of::<Q>())
    }
}

impl QueryBusBuilder {
    #[must_use]
    pub fn handler<Q: Query>(mut self, handler: Arc<dyn QueryHandler<Q>>) -> Self {
        self.handlers.insert(TypeId::of::<Q>(), Box::new(handler));
        self
    }

    #[must_use]
    pub fn middleware(mut self, middleware: Arc<dyn Middleware>) -> Self {
        self.middlewares.push(middleware);
        self
    }

    #[must_use]
    pub fn build(self) -> QueryBus {
        QueryBus {
            handlers: self.handlers,
            middlewares: self.middlewares,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use futures::executor::block_on;
    use futures::future::BoxFuture;

    use super::*;
    use arka_domain::DomainError;

    struct Echo(u32, bool);
    impl Command for Echo {
        type Output = u32;
        const NAME: &'static str = "Echo";
        fn validate(&self) -> Result<(), AppError> {
            if self.1 {
                Ok(())
            } else {
                Err(DomainError::NoAccesses.into())
            }
        }
    }

    struct NoTx;
    impl Command for NoTx {
        type Output = ();
        const NAME: &'static str = "NoTx";
        const TRANSACTIONAL: bool = false;
    }

    struct EchoHandler;
    #[async_trait]
    impl CommandHandler<Echo> for EchoHandler {
        async fn handle(&self, cmd: Echo) -> Result<u32, AppError> {
            Ok(cmd.0 * 2)
        }
    }
    #[async_trait]
    impl CommandHandler<NoTx> for EchoHandler {
        async fn handle(&self, _: NoTx) -> Result<(), AppError> {
            Ok(())
        }
    }

    struct Ping;
    impl Query for Ping {
        type Output = &'static str;
        const NAME: &'static str = "Ping";
    }
    #[async_trait]
    impl QueryHandler<Ping> for EchoHandler {
        async fn handle(&self, _: Ping) -> Result<&'static str, AppError> {
            Ok("pong")
        }
    }

    #[derive(Default)]
    struct CountingScope(Mutex<u32>);
    #[async_trait]
    impl TransactionScope for CountingScope {
        async fn run<'a>(
            &'a self,
            work: BoxFuture<'a, Result<ErasedOutput, AppError>>,
        ) -> Result<ErasedOutput, AppError> {
            *self.0.lock().unwrap() += 1;
            work.await
        }
    }

    #[test]
    fn dispatches_to_typed_handlers_through_middlewares() {
        let scope = Arc::new(CountingScope::default());
        let handler = Arc::new(EchoHandler);
        let bus = CommandBus::builder(scope.clone())
            .handler::<Echo>(handler.clone())
            .handler::<NoTx>(handler)
            .build();
        assert_eq!(block_on(bus.dispatch(Echo(21, true))).unwrap(), 42);
        assert_eq!(*scope.0.lock().unwrap(), 1);
        block_on(bus.dispatch(NoTx)).unwrap();
        assert_eq!(*scope.0.lock().unwrap(), 1, "non transactional command");
        let err = block_on(bus.dispatch(Echo(1, false))).unwrap_err();
        assert_eq!(err.code(), "validation");
        assert_eq!(
            *scope.0.lock().unwrap(),
            1,
            "validation runs before the transaction"
        );
    }

    #[test]
    fn missing_handler_is_reported() {
        let bus = CommandBus::builder_without_transactions().build();
        assert_eq!(
            block_on(bus.dispatch(Echo(1, true))).unwrap_err(),
            AppError::NoHandler("Echo")
        );
        let queries = QueryBus::builder()
            .handler::<Ping>(Arc::new(EchoHandler))
            .build();
        assert!(queries.has_handler::<Ping>());
        assert_eq!(block_on(queries.ask(Ping)).unwrap(), "pong");
    }
}
