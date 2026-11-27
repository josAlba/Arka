//! Fakes of the daily operations (tests of this crate and of the infrastructure).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_domain::inventory::AccessKind;
use arka_domain::shared::PlanId;
use arka_domain::tasks::{NetworkCost, PowerState};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::DailyContext;
use super::hooks::HookRunner;
use super::ports::{
    DailyReader, DeferredRuns, EmailError, EmailMessage, EmailSender, MemoryDailyStore, OpenAlert,
    PowerCapabilities, PowerConditions, RunSpan, SmtpConfig, SpaceSample, SshConfigScan,
    SshConfigSource, VerificationSummary, WakeError, WakeSupport,
};
use crate::background::ports::MemorySchedulePauseStore;
use crate::ops::testing::OpsFakes;
use crate::ports::{
    ConnectorError, ConnectorErrorKind, RepoError, ResolvedAccess, TransferContext,
};
use crate::source_control::ports::{ExecLimits, ExecOutput, RemoteCommand, RemoteCommands};
use crate::testing::{TestEnv, lock};

/// Power and network of a fake computer, and the wake-ups it was asked for.
#[derive(Debug, Default)]
pub struct FakePower {
    state: Mutex<PowerState>,
    wakes: Mutex<Vec<DateTime<Utc>>>,
    cancels: Mutex<u32>,
    refuse_wake: Mutex<bool>,
}

impl FakePower {
    pub fn set_state(&self, state: PowerState) {
        *lock(&self.state) = state;
    }

    pub fn on_battery(&self, on: bool) {
        lock(&self.state).on_battery = Some(on);
    }

    pub fn refuse_wake(&self) {
        *lock(&self.refuse_wake) = true;
    }

    #[must_use]
    pub fn wakes(&self) -> Vec<DateTime<Utc>> {
        lock(&self.wakes).clone()
    }

    #[must_use]
    pub fn cancels(&self) -> u32 {
        *lock(&self.cancels)
    }
}

#[async_trait]
impl PowerConditions for FakePower {
    async fn on_battery(&self) -> Option<bool> {
        lock(&self.state).on_battery
    }

    async fn network_cost(&self) -> NetworkCost {
        lock(&self.state).network
    }

    async fn ssid(&self) -> Option<String> {
        lock(&self.state).ssid.clone()
    }

    async fn schedule_wake(&self, at: DateTime<Utc>) -> Result<(), WakeError> {
        if *lock(&self.refuse_wake) {
            return Err(WakeError::NotPermitted("administrator rights".into()));
        }
        lock(&self.wakes).push(at);
        Ok(())
    }

    async fn cancel_wake(&self) -> Result<(), WakeError> {
        *lock(&self.cancels) += 1;
        Ok(())
    }

    fn capabilities(&self) -> PowerCapabilities {
        PowerCapabilities {
            battery: true,
            network_cost: true,
            ssid: true,
            wake: if *lock(&self.refuse_wake) {
                WakeSupport::NeedsPermission
            } else {
                WakeSupport::Supported
            },
            wake_message: None,
        }
    }
}

/// Records the messages instead of sending them; can be told to fail.
#[derive(Debug, Default)]
pub struct FakeEmail {
    sent: Mutex<Vec<(String, EmailMessage)>>,
    fail: Mutex<Option<EmailError>>,
}

impl FakeEmail {
    #[must_use]
    pub fn sent(&self) -> Vec<(String, EmailMessage)> {
        lock(&self.sent).clone()
    }

    pub fn fail_with(&self, error: EmailError) {
        *lock(&self.fail) = Some(error);
    }
}

#[async_trait]
impl EmailSender for FakeEmail {
    async fn send(&self, config: &SmtpConfig, message: &EmailMessage) -> Result<(), EmailError> {
        if let Some(e) = lock(&self.fail).clone() {
            return Err(e);
        }
        lock(&self.sent).push((config.host.clone(), message.clone()));
        Ok(())
    }
}

/// A [`DailyReader`] with fixed answers.
#[derive(Debug, Default)]
pub struct FakeDailyReader {
    pub runs: Mutex<Vec<RunSpan>>,
    pub averages: Mutex<HashMap<PlanId, Duration>>,
    /// Bytes stored before and from `stored_split` on (`None`: always the second).
    pub stored: Mutex<(u64, u64)>,
    pub stored_split: Mutex<Option<DateTime<Utc>>>,
    pub alerts: Mutex<Vec<OpenAlert>>,
    pub space: Mutex<Vec<SpaceSample>>,
    pub verification: Mutex<VerificationSummary>,
}

#[async_trait]
impl DailyReader for FakeDailyReader {
    async fn runs_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<RunSpan>, RepoError> {
        Ok(lock(&self.runs)
            .iter()
            .filter(|r| r.started_at < to && r.finished_at.is_none_or(|f| f >= from))
            .cloned()
            .collect())
    }

    async fn average_durations(&self, _last: u32) -> Result<HashMap<PlanId, Duration>, RepoError> {
        Ok(lock(&self.averages).clone())
    }

    async fn stored_bytes_at(&self, at: DateTime<Utc>) -> Result<u64, RepoError> {
        let (before, now) = *lock(&self.stored);
        Ok(match *lock(&self.stored_split) {
            Some(split) if at < split => before,
            _ => now,
        })
    }

    async fn open_alerts(&self) -> Result<Vec<OpenAlert>, RepoError> {
        Ok(lock(&self.alerts).clone())
    }

    async fn space(&self) -> Result<Vec<SpaceSample>, RepoError> {
        Ok(lock(&self.space).clone())
    }

    async fn verification_between(
        &self,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<VerificationSummary, RepoError> {
        Ok(*lock(&self.verification))
    }
}

/// A fixed `~/.ssh/config`.
#[derive(Debug, Default)]
pub struct FakeSshConfig {
    pub scan: Mutex<SshConfigScan>,
}

#[async_trait]
impl SshConfigSource for FakeSshConfig {
    async fn scan(&self) -> Result<SshConfigScan, RepoError> {
        Ok(lock(&self.scan).clone())
    }

    fn agent_available(&self) -> bool {
        true
    }

    fn default_user(&self) -> Option<String> {
        Some("ana".to_owned())
    }
}

/// How the fake command runner answers.
#[derive(Debug, Clone)]
pub enum HookAnswer {
    Exit(i32, String),
    Timeout,
    Refused,
}

/// One run of the fake: `(access, program, args, timeout)`.
pub type HookCall = (AccessKind, String, Vec<String>, Duration);

/// A [`RemoteCommand`] for SFTP and Local that records what it ran.
#[derive(Debug, Default)]
pub struct FakeHookCommand {
    answers: Mutex<HashMap<String, HookAnswer>>,
    calls: Mutex<Vec<HookCall>>,
}

impl FakeHookCommand {
    /// What `program` answers (default: exit 0, no output).
    pub fn answer(&self, program: &str, answer: HookAnswer) {
        lock(&self.answers).insert(program.to_owned(), answer);
    }

    /// `(access, program, args, timeout)` of every run.
    #[must_use]
    pub fn calls(&self) -> Vec<HookCall> {
        lock(&self.calls).clone()
    }
}

#[async_trait]
impl RemoteCommand for FakeHookCommand {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Sftp | AccessKind::Local)
    }

    async fn run(
        &self,
        conn: &ResolvedAccess,
        _cwd: Option<&arka_domain::tasks::RemotePath>,
        program: &str,
        args: &[String],
        limits: &ExecLimits,
        _ctx: &TransferContext,
    ) -> Result<ExecOutput, ConnectorError> {
        lock(&self.calls).push((
            conn.kind(),
            program.to_owned(),
            args.to_vec(),
            limits.timeout,
        ));
        match lock(&self.answers).get(program).cloned() {
            None => Ok(ExecOutput {
                status: Some(0),
                ..ExecOutput::default()
            }),
            Some(HookAnswer::Exit(code, out)) => {
                let mut stdout = out.into_bytes();
                let truncated = stdout.len() > limits.max_output;
                stdout.truncate(limits.max_output);
                Ok(ExecOutput {
                    status: Some(code),
                    stdout,
                    stderr: Vec::new(),
                    truncated,
                })
            }
            Some(HookAnswer::Timeout) => Err(ConnectorError::new(
                ConnectorErrorKind::Timeout,
                "timed out",
            )),
            Some(HookAnswer::Refused) => Err(ConnectorError::new(
                ConnectorErrorKind::Network,
                "connection refused",
            )),
        }
    }
}

/// Every fake, and their [`DailyContext`].
pub struct DailyFakes {
    pub store: Arc<MemoryDailyStore>,
    pub power: Arc<FakePower>,
    pub deferred: Arc<DeferredRuns>,
    pub email: Arc<FakeEmail>,
    pub reader: Arc<FakeDailyReader>,
    pub ssh: Arc<FakeSshConfig>,
    pub commands: Arc<FakeHookCommand>,
    pub pause: Arc<MemorySchedulePauseStore>,
    pub ops: OpsFakes,
    pub ctx: DailyContext,
}

impl DailyFakes {
    #[must_use]
    pub fn new(env: &TestEnv) -> Self {
        let store = Arc::new(MemoryDailyStore::default());
        let power = Arc::new(FakePower::default());
        let deferred = Arc::new(DeferredRuns::default());
        let email = Arc::new(FakeEmail::default());
        let reader = Arc::new(FakeDailyReader::default());
        let ssh = Arc::new(FakeSshConfig::default());
        let commands = Arc::new(FakeHookCommand::default());
        let pause = Arc::new(MemorySchedulePauseStore::default());
        let ops = OpsFakes::new();
        let runner = HookRunner::new(
            RemoteCommands::new(vec![commands.clone()]),
            env.servers.clone(),
            env.secrets.clone(),
        );
        let ctx = DailyContext {
            store: store.clone(),
            power: power.clone(),
            deferred: deferred.clone(),
            email: email.clone(),
            reader: reader.clone(),
            ssh_config: ssh.clone(),
            hooks: runner,
            pause: pause.clone(),
            notifier: ops.notifier.clone(),
            webhook: ops.webhook.clone(),
            activity: ops.activity.clone(),
        };
        Self {
            store,
            power,
            deferred,
            email,
            reader,
            ssh,
            commands,
            pause,
            ops,
            ctx,
        }
    }

    /// The pipeline of `env` with the hook runner of these fakes.
    #[must_use]
    pub fn pipeline(&self, env: &TestEnv) -> crate::execution::BackupPipeline {
        env.pipeline().with_hooks(self.ctx.hooks.clone())
    }

    #[must_use]
    pub fn commands(&self, env: &TestEnv) -> crate::bus::CommandBus {
        super::register_commands(
            crate::bus::CommandBus::builder_without_transactions(),
            &env.ctx,
            &self.ctx,
        )
        .build()
    }

    #[must_use]
    pub fn queries(&self, env: &TestEnv) -> crate::bus::QueryBus {
        super::register_queries(crate::bus::QueryBus::builder(), &env.ctx, &self.ctx).build()
    }
}
