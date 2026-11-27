//! CQRS buses (SDD §9.1): typed registries with middlewares.

mod buses;
mod message;
mod middleware;

pub use buses::{CommandBus, CommandBusBuilder, QueryBus, QueryBusBuilder};
pub use message::{Command, CommandHandler, Query, QueryHandler};
pub use middleware::{
    ErasedOutput, MessageInfo, MessageKind, Middleware, Next, NoTransaction, TracingMiddleware,
    TransactionMiddleware, TransactionScope, ValidationMiddleware,
};
