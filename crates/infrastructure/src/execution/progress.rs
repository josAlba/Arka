//! Live progress runtime (SDD §10.4): samples the [`ProgressRegistry`] every 100 ms and hands
//! the active runs to a callback (the UI bridge emits them as `run://progress`).

use std::sync::Arc;
use std::time::Duration;

use arka_application::dto::RunProgressDto;
use arka_application::ports::ProgressRegistry;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

/// Sampling period of the live progress.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Samples the registry every `interval` until `shutdown`, calling `emit` with every active
/// run. Nothing is emitted while no run is active, except one empty sample right after the
/// last run ends (so the UI can clear it).
pub fn spawn_progress_sampler<F>(
    registry: Arc<dyn ProgressRegistry>,
    interval: Duration,
    shutdown: CancellationToken,
    emit: F,
) -> JoinHandle<()>
where
    F: Fn(Vec<RunProgressDto>) + Send + Sync + 'static,
{
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut was_active = false;
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                _ = ticker.tick() => {}
            }
            let sample = registry.snapshot();
            let active = !sample.is_empty();
            if active || was_active {
                emit(sample);
            }
            was_active = active;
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
        let registry = Arc::new(MemoryProgressRegistry::new(Arc::new(FixedClock::default())));
        let samples: Arc<Mutex<Vec<Vec<RunProgressDto>>>> = Arc::default();
        let seen = samples.clone();
        let shutdown = CancellationToken::new();
        let handle = spawn_progress_sampler(
            registry.clone(),
            PROGRESS_INTERVAL,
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
