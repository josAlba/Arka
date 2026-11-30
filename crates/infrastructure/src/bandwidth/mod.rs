//! Bandwidth limits (SDD §10.17, ADR-013 §10): token buckets per scope and direction, the
//! [`TokenBucketGovernor`] that gives each operation its [`arka_application::ports::Throttle`],
//! the throttled readers and writers the adapters wrap their streams in, the decorators of
//! the server connectors and the store of the general limit.

mod bucket;
mod clock;
mod connectors;
mod governor;
mod io;
mod settings;

pub use bucket::{MIN_CAPACITY, TokenBucket};
pub use clock::{MonotonicClock, TokioMonotonic};
pub use connectors::{
    ThrottledDumper, ThrottledFileSource, ThrottledFileWriter, ThrottledRemoteFs, ThrottledRestorer,
};
pub use governor::{LocalTime, TokenBucketGovernor, system_local_time};
pub use io::{ThrottledRead, ThrottledWrite, ctx_pace, pace_of, throttled_reader};
pub use settings::SqliteBandwidthSettings;
