//! Tests of the encryption of a destination (SDD §16.1) with the fake `age`: enabling,
//! unlocking, changing the password, the recovery key, rotating, the copies a run encrypts,
//! a sealed primary feeding the synchronizer, transfers that re-encrypt and the snapshots.

#![allow(clippy::unwrap_used)]

use arka_domain::tasks::{PlanTarget, PlanTargets};
use futures::executor::block_on;
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use super::commands::{
    ChangeDestinationPassword, DisableDestinationEncryption, EnableDestinationEncryption,
    LockDestination, RotateDestinationKey, TransferDestination, UnlockDestination,
};
use super::crypto::{IDENTITY_FILE, RECIPIENTS_FILE, RECOVERY_FILE};
use super::dto::TransferModeDto;
use super::queries::{ListDestinations, PrepareDestinationEncryption};
use super::sync::{CopySynchronizer, NoProgress};
use super::testing::StorageFakes;
use super::transfer::{DestinationTransferService, NoTransferProgress};
use crate::error::{AppError, CryptoProblem};
use crate::execution::RunOutcome;
use crate::testing::{TestEnv, mysql_access};

const PASSWORD: &str = "Tr3s-Tigres-Tristes";

fn secret(s: &str) -> SecretString {
    SecretString::from(s.to_owned())
}

fn words() -> String {
    (1..=24)
        .map(|i| format!("word{i:02}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn enable(fakes: &StorageFakes, env: &TestEnv, id: &str) -> Result<(), AppError> {
    block_on(fakes.commands(env).dispatch(EnableDestinationEncryption {
        destination_id: id.to_owned(),
        password: secret(PASSWORD),
        recovery_key: secret(&words()),
        remember: false,
        previous_password: None,
    }))
}

#[test]
fn enabling_writes_the_keys_and_only_public_data() {
    let env = TestEnv::new();
    let fakes = StorageFakes::new(&env);
    let (usb, store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let id = usb.id().to_string();
    // A weak password is refused before anything is written.
    let weak = block_on(fakes.commands(&env).dispatch(EnableDestinationEncryption {
        destination_id: id.clone(),
        password: secret("short"),
        recovery_key: secret(&words()),
        remember: false,
        previous_password: None,
    }));
    assert!(matches!(
        weak,
        Err(AppError::Validation(arka_domain::DomainError::WeakPassword))
    ));
    // A wrong recovery key too.
    let bad = block_on(fakes.commands(&env).dispatch(EnableDestinationEncryption {
        destination_id: id.clone(),
        password: secret(PASSWORD),
        recovery_key: secret("one two three"),
        remember: false,
        previous_password: None,
    }));
    assert_eq!(
        bad,
        Err(AppError::Crypto(CryptoProblem::InvalidRecoveryKey))
    );
    enable(&fakes, &env, &id).unwrap();
    for file in [IDENTITY_FILE, RECOVERY_FILE, RECIPIENTS_FILE] {
        assert!(store.file(&format!(".arka/{file}")).is_some(), "{file}");
    }
    let d = fakes.destinations.get_now(usb.id());
    let enc = d.encryption().unwrap();
    assert!(enc.recipient.as_str().starts_with("age1"));
    // Nothing secret was kept: no password in the keychain (not remembered) and the
    // listing only shows public data.
    let remembered = format!("arka/destination/{id}/encryption");
    assert!(env.secrets.get_sync(&remembered).is_none());
    let list = block_on(fakes.queries(&env).ask(ListDestinations {})).unwrap();
    let card = list.iter().find(|c| c.id == id).unwrap();
    assert!(card.encrypted);
    let e = card.encryption.as_ref().unwrap();
    assert!(e.unlocked && !e.remembered);
    assert_eq!(e.key_id, enc.key.as_str());
    // Enabled twice is refused.
    assert!(enable(&fakes, &env, &id).is_err());
}

#[test]
fn unlock_lock_password_change_and_recovery_key() {
    let env = TestEnv::new();
    let fakes = StorageFakes::new(&env);
    let (usb, _store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let id = usb.id().to_string();
    enable(&fakes, &env, &id).unwrap();
    let bus = fakes.commands(&env);
    block_on(bus.dispatch(LockDestination {
        destination_id: id.clone(),
    }))
    .unwrap();
    assert!(!fakes.ctx.keys.is_unlocked(usb.id()));
    // Wrong password.
    let wrong = block_on(bus.dispatch(UnlockDestination {
        destination_id: id.clone(),
        password: Some(secret("nope-nope-nope")),
        recovery_key: None,
        remember: false,
    }));
    assert_eq!(wrong, Err(AppError::Crypto(CryptoProblem::WrongPassword)));
    // Right password, remembered in the keychain.
    block_on(bus.dispatch(UnlockDestination {
        destination_id: id.clone(),
        password: Some(secret(PASSWORD)),
        recovery_key: None,
        remember: true,
    }))
    .unwrap();
    assert!(fakes.ctx.keys.is_unlocked(usb.id()));
    let remembered = format!("arka/destination/{id}/encryption");
    assert_eq!(env.secrets.get_sync(&remembered).as_deref(), Some(PASSWORD));
    // The password was forgotten: the recovery key sets a new one.
    block_on(bus.dispatch(ChangeDestinationPassword {
        destination_id: id.clone(),
        current_password: None,
        recovery_key: Some(secret(&words().to_uppercase())),
        new_password: secret("Otra-Clave-Mas-Larga-2026"),
        remember: false,
    }))
    .unwrap();
    assert!(
        env.secrets.get_sync(&remembered).is_none(),
        "not remembered any more"
    );
    block_on(bus.dispatch(LockDestination {
        destination_id: id.clone(),
    }))
    .unwrap();
    assert_eq!(
        block_on(bus.dispatch(UnlockDestination {
            destination_id: id.clone(),
            password: Some(secret(PASSWORD)),
            recovery_key: None,
            remember: false,
        })),
        Err(AppError::Crypto(CryptoProblem::WrongPassword))
    );
    block_on(bus.dispatch(UnlockDestination {
        destination_id: id.clone(),
        password: Some(secret("Otra-Clave-Mas-Larga-2026")),
        recovery_key: None,
        remember: false,
    }))
    .unwrap();
    assert_eq!(env.events_named("DestinationPasswordChanged"), 1);
}

#[test]
fn rotation_keeps_the_old_keys_and_disabling_keeps_the_files() {
    let env = TestEnv::new();
    let fakes = StorageFakes::new(&env);
    let (usb, store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let id = usb.id().to_string();
    enable(&fakes, &env, &id).unwrap();
    let first = fakes
        .destinations
        .get_now(usb.id())
        .encryption()
        .unwrap()
        .key
        .clone();
    block_on(fakes.commands(&env).dispatch(RotateDestinationKey {
        destination_id: id.clone(),
        password: secret(PASSWORD),
        recovery_key: secret(&words()),
    }))
    .unwrap();
    let enc = fakes
        .destinations
        .get_now(usb.id())
        .encryption()
        .unwrap()
        .clone();
    assert_ne!(enc.key, first);
    assert_eq!(enc.previous[0].0, first);
    let identity = String::from_utf8(store.file(".arka/keys/identity.age").unwrap()).unwrap();
    assert_eq!(identity.lines().count(), 3, "password line + two keys");
    block_on(fakes.commands(&env).dispatch(DisableDestinationEncryption {
        destination_id: id.clone(),
    }))
    .unwrap();
    assert!(fakes.destinations.get_now(usb.id()).encryption().is_none());
    assert!(store.file(".arka/keys/identity.age").is_some());
    // Enabling again needs the password of the keys already there, and keeps them.
    let again = block_on(fakes.commands(&env).dispatch(EnableDestinationEncryption {
        destination_id: id.clone(),
        password: secret("Nueva-Clave-Distinta-1"),
        recovery_key: secret(&words()),
        remember: false,
        previous_password: None,
    }));
    assert_eq!(again, Err(AppError::Crypto(CryptoProblem::WrongPassword)));
    block_on(fakes.commands(&env).dispatch(EnableDestinationEncryption {
        destination_id: id,
        password: secret("Nueva-Clave-Distinta-1"),
        recovery_key: secret(&words()),
        remember: false,
        previous_password: Some(secret(PASSWORD)),
    }))
    .unwrap();
    assert_eq!(
        fakes
            .destinations
            .get_now(usb.id())
            .encryption()
            .unwrap()
            .previous
            .len(),
        2
    );
}

#[test]
fn prepare_gives_24_words() {
    let env = TestEnv::new();
    let fakes = StorageFakes::new(&env);
    let key = block_on(fakes.queries(&env).ask(PrepareDestinationEncryption)).unwrap();
    assert_eq!(key.words.len(), 24);
    assert_eq!(key.min_password_chars, 12);
}

fn run(env: &TestEnv, fakes: &StorageFakes, plan: &arka_domain::tasks::BackupPlan) -> RunOutcome {
    let id = env.queue_run(plan);
    let pipeline = env.pipeline().with_storage(fakes.ctx.clone());
    block_on(pipeline.execute(id, CancellationToken::new())).unwrap()
}

fn retarget(env: &TestEnv, plan: &arka_domain::tasks::BackupPlan, targets: Vec<PlanTarget>) {
    let mut stored = env.plan(plan.id());
    stored
        .change_targets(PlanTargets::new(targets).unwrap(), env.clock.now())
        .unwrap();
    block_on(crate::ports::PlanRepository::save(&*env.plans, &mut stored)).unwrap();
}

fn env_with_plan() -> (TestEnv, StorageFakes, arka_domain::tasks::BackupPlan) {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan(&server, "shop");
    let fakes = StorageFakes::new(&env);
    (env, fakes, plan)
}

#[test]
fn a_run_encrypts_the_copies_of_an_encrypted_destination_without_its_password() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    enable(&fakes, &env, &usb.id().to_string()).unwrap();
    // The session is locked: copies are made with the public key only.
    fakes.ctx.keys.forget(usb.id());
    let mac = arka_domain::storage::THIS_MAC_DESTINATION;
    retarget(
        &env,
        &plan,
        vec![PlanTarget::primary(mac), PlanTarget::copy(usb.id())],
    );
    let outcome = run(&env, &fakes, &env.plan(plan.id()));
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    let version = env.versions.all().pop().unwrap();
    let copy = version.copy(usb.id()).unwrap();
    assert!(copy.is_sealed());
    assert_ne!(copy.sha256(), Some(version.sha256()));
    let sealed = version.copy_file(usb.id());
    assert_eq!(store.zips(), Vec::<String>::new());
    assert!(store.file(sealed.as_str()).is_some(), "{sealed}");
    assert!(!version.copy(mac).unwrap().is_sealed());
    assert!(env.store.staging_is_empty());
    // Tiny test copies say nothing about the speed: nothing recorded.
    assert_eq!(env.events_named("DestinationSpeedMeasured"), 0);
}

#[test]
fn a_sealed_primary_feeds_pending_copies_only_when_unlocked() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, _usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let (disk, disk_store) = fakes.seed_usb(&env, "Disco", "BBBB-2222");
    enable(&fakes, &env, &usb.id().to_string()).unwrap();
    fakes.ctx.keys.forget(usb.id());
    retarget(
        &env,
        &plan,
        vec![PlanTarget::primary(usb.id()), PlanTarget::copy(disk.id())],
    );
    disk_store.unplug();
    let outcome = run(&env, &fakes, &env.plan(plan.id()));
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    disk_store.plug();
    let sync = CopySynchronizer::new(fakes.ctx.clone(), std::sync::Arc::new(NoProgress));
    let report = block_on(sync.deliver(disk.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.delivered, 0, "the primary is locked: still pending");
    block_on(fakes.commands(&env).dispatch(UnlockDestination {
        destination_id: usb.id().to_string(),
        password: Some(secret(PASSWORD)),
        recovery_key: None,
        remember: false,
    }))
    .unwrap();
    let report = block_on(sync.deliver(disk.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.delivered, 1);
    let version = env.versions.all().pop().unwrap();
    let copy = version.copy(disk.id()).unwrap();
    assert!(copy.state().is_available() && !copy.is_sealed());
    assert_eq!(disk_store.zips(), vec![version.file().to_string()]);
    assert!(env.store.staging_is_empty());
}

#[test]
fn transfers_reencrypt_and_ask_before_leaving_copies_in_clear() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, _) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let (disk, disk_store) = fakes.seed_usb(&env, "Disco", "BBBB-2222");
    enable(&fakes, &env, &usb.id().to_string()).unwrap();
    retarget(&env, &plan, vec![PlanTarget::primary(usb.id())]);
    let outcome = run(&env, &fakes, &env.plan(plan.id()));
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    let transfer = |allow: bool| TransferDestination {
        from_id: usb.id().to_string(),
        to_id: disk.id().to_string(),
        mode: TransferModeDto::Copy,
        plan_ids: None,
        retarget_plans: false,
        remove_source: false,
        allow_decrypt: allow,
    };
    // In clear only after an explicit confirmation.
    assert_eq!(
        block_on(fakes.commands(&env).dispatch(transfer(false))),
        Err(AppError::Crypto(CryptoProblem::DecryptNotConfirmed))
    );
    // A locked source must be unlocked first.
    fakes.ctx.keys.forget(usb.id());
    assert!(matches!(
        block_on(fakes.commands(&env).dispatch(transfer(true))),
        Err(AppError::Crypto(CryptoProblem::Locked(_)))
    ));
    block_on(fakes.commands(&env).dispatch(UnlockDestination {
        destination_id: usb.id().to_string(),
        password: Some(secret(PASSWORD)),
        recovery_key: None,
        remember: false,
    }))
    .unwrap();
    let id = block_on(fakes.commands(&env).dispatch(transfer(true))).unwrap();
    let service = DestinationTransferService::new(
        fakes.ctx.clone(),
        std::sync::Arc::new(NoTransferProgress),
        std::sync::Arc::new(NoProgress),
    );
    block_on(service.run(
        id.parse().unwrap(),
        &CancellationToken::new(),
        &CancellationToken::new(),
    ))
    .unwrap();
    let version = env.versions.all().pop().unwrap();
    let copy = version.copy(disk.id()).unwrap();
    assert!(copy.state().is_available() && !copy.is_sealed());
    assert_eq!(copy.sha256(), Some(version.sha256()));
    assert_eq!(disk_store.zips(), vec![version.file().to_string()]);
    assert!(env.store.staging_is_empty());
}

/// A sealed copy the registry has, but nothing proves it is the version (an older registry).
#[test]
fn a_transfer_never_deletes_a_recorded_copy_before_it_has_a_sound_one() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    enable(&fakes, &env, &usb.id().to_string()).unwrap();
    let mac = arka_domain::storage::THIS_MAC_DESTINATION;
    retarget(
        &env,
        &plan,
        vec![PlanTarget::primary(mac), PlanTarget::copy(usb.id())],
    );
    run(&env, &fakes, &env.plan(plan.id()));
    let mut version = env.versions.all().pop().unwrap();
    assert!(
        version.is_transferred(mac, usb.id()),
        "the copy of a run was encrypted from checked content"
    );
    let sealed = version.copy_file(usb.id());
    let copy = version.copy(usb.id()).unwrap().clone();
    let now = env.clock.now();
    version
        .copy_stored(
            usb.id(),
            arka_domain::tasks::TargetRole::Copy,
            (copy.stored_size().unwrap(), copy.sha256().unwrap().clone()),
            now,
        )
        .unwrap();
    version.seal_copy(usb.id(), copy.key().cloned()).unwrap();
    assert!(!version.is_transferred(mac, usb.id()));
    block_on(crate::ports::VersionRepository::save(
        &*env.versions,
        &mut version,
    ))
    .unwrap();
    // The source rotted: its content is not the version any more.
    env.store.put_file(version.file().as_str(), b"rotten");
    let before = store.file(sealed.as_str()).unwrap();
    let id = block_on(fakes.commands(&env).dispatch(TransferDestination {
        from_id: mac.to_string(),
        to_id: usb.id().to_string(),
        mode: TransferModeDto::Move,
        plan_ids: None,
        retarget_plans: false,
        remove_source: false,
        allow_decrypt: false,
    }))
    .unwrap();
    let service = super::transfer::DestinationTransferService::new(
        fakes.ctx.clone(),
        std::sync::Arc::new(super::transfer::NoTransferProgress),
        std::sync::Arc::new(NoProgress),
    );
    let done = block_on(service.run(
        id.parse().unwrap(),
        &CancellationToken::new(),
        &CancellationToken::new(),
    ))
    .unwrap();
    assert_eq!((done.copied, done.released), (0, 0), "{done:?}");
    assert_eq!(store.file(sealed.as_str()).unwrap(), before, "untouched");
    assert!(
        env.version(version.id())
            .copy(usb.id())
            .unwrap()
            .state()
            .is_available()
    );
}
