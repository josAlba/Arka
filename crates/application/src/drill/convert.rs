//! DTOs ↔ settings of the drills.

use arka_domain::drill::{PlanCadence, TestServerChoice};
use arka_domain::inventory::{AccessKind, Server};
use arka_domain::shared::ServerId;

use super::dto::{CadenceModeDto, PlanCadenceDto, TestServerChoiceDto, TestServerModeDto};
use crate::error::AppError;
use crate::support::parse_id;

pub(crate) fn cadence_dto(c: PlanCadence) -> PlanCadenceDto {
    match c {
        PlanCadence::Inherit => PlanCadenceDto {
            mode: CadenceModeDto::Inherit,
            every_days: None,
        },
        PlanCadence::Off => PlanCadenceDto {
            mode: CadenceModeDto::Off,
            every_days: None,
        },
        PlanCadence::Every(days) => PlanCadenceDto {
            mode: CadenceModeDto::Every,
            every_days: Some(days),
        },
    }
}

pub(crate) fn cadence_of(dto: PlanCadenceDto) -> Result<PlanCadence, AppError> {
    let cadence = match dto.mode {
        CadenceModeDto::Inherit => PlanCadence::Inherit,
        CadenceModeDto::Off => PlanCadence::Off,
        CadenceModeDto::Every => PlanCadence::Every(dto.every_days.unwrap_or(0)),
    };
    Ok(cadence.validated()?)
}

pub(crate) fn test_server_dto(c: TestServerChoice) -> TestServerChoiceDto {
    match c {
        TestServerChoice::Inherit => TestServerChoiceDto {
            mode: TestServerModeDto::Inherit,
            server_id: None,
        },
        TestServerChoice::None => TestServerChoiceDto {
            mode: TestServerModeDto::None,
            server_id: None,
        },
        TestServerChoice::Server(id) => TestServerChoiceDto {
            mode: TestServerModeDto::Server,
            server_id: Some(id.to_string()),
        },
    }
}

pub(crate) fn test_server_of(dto: &TestServerChoiceDto) -> Result<TestServerChoice, AppError> {
    Ok(match dto.mode {
        TestServerModeDto::Inherit => TestServerChoice::Inherit,
        TestServerModeDto::None => TestServerChoice::None,
        TestServerModeDto::Server => {
            let raw = dto.server_id.as_deref().unwrap_or_default();
            TestServerChoice::Server(parse_id::<ServerId>(raw)?)
        }
    })
}

/// The database engines of a server a drill can restore into.
pub(crate) fn engines(server: &Server) -> Vec<String> {
    [AccessKind::MySql, AccessKind::Postgres]
        .into_iter()
        .filter(|k| server.access(*k).is_some())
        .map(|k| match k {
            AccessKind::Postgres => "postgres".to_owned(),
            _ => "mysql".to_owned(),
        })
        .collect()
}
