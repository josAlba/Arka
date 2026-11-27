//! Commands, queries and their handlers (SDD §9.1).

use async_trait::async_trait;

use crate::error::AppError;

/// A request that mutates state and returns, at most, an id.
pub trait Command: Send + 'static {
    type Output: Send + 'static;
    /// Stable name used in traces and errors (`RegisterServer`).
    const NAME: &'static str;
    /// Whether the transaction middleware wraps the handler. Commands whose side effects must
    /// be visible to other components right away (e.g. `RunPlanNow` submits to the executor)
    /// opt out.
    const TRANSACTIONAL: bool = true;

    /// Syntactic validation (value objects), run by the validation middleware before the
    /// handler and outside any transaction.
    fn validate(&self) -> Result<(), AppError> {
        Ok(())
    }
}

/// A request that never mutates state.
pub trait Query: Send + 'static {
    type Output: Send + 'static;
    const NAME: &'static str;

    fn validate(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[async_trait]
pub trait CommandHandler<C: Command>: Send + Sync {
    async fn handle(&self, cmd: C) -> Result<C::Output, AppError>;
}

#[async_trait]
pub trait QueryHandler<Q: Query>: Send + Sync {
    async fn handle(&self, query: Q) -> Result<Q::Output, AppError>;
}
