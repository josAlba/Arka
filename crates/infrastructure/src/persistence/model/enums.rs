//! Domain enums ⇄ the strings stored in columns and JSON (their `as_str`).

use arka_application::ports::RepoError;
use arka_domain::catalog::DeletionReason;
use arka_domain::execution::{PhaseOutcome, RunErrorKind, RunPhase, RunState, SkipReason};
use arka_domain::inventory::{AccessKind, FtpSecurity, ServerHealth, TlsMode};
use arka_domain::tasks::{CompressionMethod, MisfirePolicy, SourceKind};

use crate::persistence::codec::corrupt;

fn find<T: Copy>(
    all: &[T],
    as_str: impl Fn(T) -> &'static str,
    raw: &str,
    what: &str,
) -> Result<T, RepoError> {
    all.iter()
        .copied()
        .find(|v| as_str(*v) == raw)
        .ok_or_else(|| corrupt(format!("unknown {what} '{raw}'")))
}

pub(crate) fn access_kind(raw: &str) -> Result<AccessKind, RepoError> {
    find(&AccessKind::ALL, AccessKind::as_str, raw, "access kind")
}

pub(crate) fn server_health(raw: &str) -> Result<ServerHealth, RepoError> {
    use ServerHealth as H;
    find(
        &[H::Online, H::Degraded, H::Offline, H::Unknown],
        H::as_str,
        raw,
        "health",
    )
}

pub(crate) fn tls_mode(raw: &str) -> Result<TlsMode, RepoError> {
    use TlsMode as T;
    find(
        &[T::Disabled, T::Preferred, T::Required, T::VerifyIdentity],
        T::as_str,
        raw,
        "tls mode",
    )
}

pub(crate) fn ftp_security(raw: &str) -> Result<FtpSecurity, RepoError> {
    use FtpSecurity as F;
    find(
        &[F::Plain, F::ExplicitTls, F::ImplicitTls],
        F::as_str,
        raw,
        "ftp security",
    )
}

pub(crate) fn source_kind(raw: &str) -> Result<SourceKind, RepoError> {
    find(
        &[SourceKind::Database, SourceKind::Files],
        SourceKind::as_str,
        raw,
        "source kind",
    )
}

pub(crate) fn misfire(raw: &str) -> Result<MisfirePolicy, RepoError> {
    find(
        &[MisfirePolicy::RunOnce, MisfirePolicy::Skip],
        MisfirePolicy::as_str,
        raw,
        "misfire policy",
    )
}

pub(crate) fn compression(raw: &str) -> Result<CompressionMethod, RepoError> {
    find(
        &[CompressionMethod::Deflate, CompressionMethod::Zstd],
        CompressionMethod::as_str,
        raw,
        "compression",
    )
}

pub(crate) fn run_state(raw: &str) -> Result<RunState, RepoError> {
    use RunState as S;
    find(
        &[
            S::Queued,
            S::Running,
            S::Retrying,
            S::Succeeded,
            S::Failed,
            S::Cancelling,
            S::Cancelled,
            S::Skipped,
        ],
        S::as_str,
        raw,
        "run state",
    )
}

pub(crate) fn run_phase(raw: &str) -> Result<RunPhase, RepoError> {
    find(&RunPhase::ALL, RunPhase::as_str, raw, "run phase")
}

pub(crate) fn phase_outcome(raw: &str) -> Result<PhaseOutcome, RepoError> {
    use PhaseOutcome as O;
    find(
        &[O::Completed, O::Failed, O::Cancelled],
        O::as_str,
        raw,
        "phase outcome",
    )
}

pub(crate) fn run_error_kind(raw: &str) -> Result<RunErrorKind, RepoError> {
    use RunErrorKind as K;
    find(
        &[K::Transient, K::Permanent, K::Cancelled],
        K::as_str,
        raw,
        "run error kind",
    )
}

pub(crate) fn skip_reason(raw: &str) -> Result<SkipReason, RepoError> {
    find(
        &[SkipReason::AlreadyRunning, SkipReason::SourceVolumeAbsent],
        SkipReason::as_str,
        raw,
        "skip reason",
    )
}

pub(crate) fn deletion_reason(raw: &str) -> Result<DeletionReason, RepoError> {
    DeletionReason::parse(raw).ok_or_else(|| corrupt(format!("unknown deletion reason '{raw}'")))
}
