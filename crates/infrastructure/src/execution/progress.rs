//! Live progress runtime (SDD §10.4): samples the [`ProgressRegistry`] every 100 ms and hands
//! the active runs to a callback (the UI bridge emits them as `run://progress`).

use std::sync::Arc;
use std::time::Duration;

use arka_application::dto::RunProgressDto;
use arka_application::ports::ProgressRegistry;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Sampling period of the live progress while a run is active.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Safety net of the idle sleep (a run opening always wakes the sampler).
const IDLE_FALLBACK: Duration = Duration::from_secs(60);

/// Samples the registry at `interval` while runs are active, calling `emit` with every active
/// run. With no active run nothing is emitted (except one empty sample right after the last
/// run ends) and the task sleeps on `wake` until a run opens: no 10 Hz timer in the background.
pub fn spawn_progress_sampler<F>(
    registry: Arc<dyn ProgressRegistry>,
    interval: Duration,
    wake: Option<Arc<Notify>>,
    shutdown: CancellationToken,
    emit: F,
) -> JoinHandle<()>
where
    F: Fn(Vec<RunProgressDto>) + Send + Sync + 'static,
{
    tokio::spawn(async move {
        let mut was_active = false;
        loop {
            let sample = registry.snapshot();
            let active = !sample.is_empty();
            if active || was_active {
                emit(sample);
            }
            was_active = active;
            if active || wake.is_none() {
                tokio::select! {
                    biased;
                    () = shutdown.cancelled() => break,
                    () = tokio::time::sleep(interval) => {}
                }
            } else if let Some(wake) = &wake {
                tokio::select! {
                    biased;
                    () = shutdown.cancelled() => break,
                    () = wake.notified() => {}
                    () = tokio::time::sleep(IDLE_FALLBACK) => {}
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use arka_application::execution::MemoryProgressRegistry;
    use arka_application::ports::ProgressUpdate;
    use arka_application::testing::FixedClock;
    use arka_domain::execution::RunPhase;
    use arka_domain::shared::{PlanId, RunId, ServerId};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn emits_active_runs_and_one_final_empty_sample() {
        let wake = Arc::new(tokio::sync::Notify::new());
        let registry = Arc::new(
            MemoryProgressRegistry::new(Arc::new(FixedClock::default())).with_activity_notifier({
                let wake = wake.clone();
                move || wake.notify_one()
            }),
        );
        let samples: Arc<Mutex<Vec<Vec<RunProgressDto>>>> = Arc::default();
        let seen = samples.clone();
        let shutdown = CancellationToken::new();
        let handle = spawn_progress_sampler(
            registry.clone(),
            PROGRESS_INTERVAL,
            Some(wake),
            shutdown.clone(),
            move |s| seen.lock().unwrap().push(s),
        );
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(samples.lock().unwrap().is_empty(), "idle: nothing emitted");

        let run = RunId::new();
        let sink = registry.open(run, PlanId::new(), ServerId::new());
        sink.publish(ProgressUpdate::phase_start(RunPhase::Extracting));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let count = samples.lock().unwrap().len();
        assert!((2..=4).contains(&count), "{count} samples");
        assert_eq!(samples.lock().unwrap()[0][0].run_id, run.to_string());

        registry.close(run);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let all = samples.lock().unwrap().clone();
        assert!(all.last().unwrap().is_empty(), "final empty sample");
        assert_eq!(all.iter().filter(|s| s.is_empty()).count(), 1);

        shutdown.cancel();
        handle.await.unwrap();
    }
}
