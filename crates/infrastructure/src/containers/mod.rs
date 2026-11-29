//! Containers (ADR-010, SDD §6.8–6.9, §10.5): the Docker adapter (`ContainerProbe` and the
//! access test), the SQLite repositories and read models of the Containers tab, and the
//! [`ContainerMonitor`] runtime.

pub(crate) mod activity;
mod actuator;
mod history;
mod metrics;
pub(crate) mod model;
mod monitor;
mod probe;
mod projector;
mod reader;
mod repos;
mod volumes;

pub use actuator::DockerActuator;
pub use history::{
    MetricsRecorder, MinuteAccumulator, SqliteMetricsHistory, bucket as history_bucket,
};
pub use metrics::{MetricsWindow, WINDOW as METRICS_WINDOW, rates};
pub use monitor::{
    Cadence, ContainerMonitor, ContainerTelemetry, MonitorConfig, MonitorDeps, NoTelemetry, cadence,
};
pub use probe::{DockerProbe, DockerSession, unreachable_reason};
pub(crate) use probe::{HostKeys, target as docker_target};
pub use projector::ContainerMapProjector;
pub use reader::SqliteContainerMapReader;
pub use repos::{
    SqliteContainerGroupRepository, SqliteContainerInventoryRepository, SqliteMonitoringSwitch,
};
pub use volumes::DockerVolumeConnector;
