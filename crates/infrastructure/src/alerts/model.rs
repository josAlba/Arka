//! JSON of the notification centre: the subject of an alert (`alerts.subject_json`) and the
//! events of the outbox (`DomainEvent::Alert`).

use std::collections::BTreeMap;

use arka_application::ports::RepoError;
use arka_domain::ops::{AlertEvent, AlertSubject, SpacePath};
use arka_domain::shared::AlertId;
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{parse, parse_ts, ts, valid};
use crate::space::model::subject_from;

/// The subject of an alert, with everything needed to rebuild it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum SubjectJson {
    Server {
        server: String,
    },
    Plan {
        plan: String,
        server: String,
    },
    Restore {
        restore: String,
    },
    Version {
        version: String,
        plan: String,
    },
    Container {
        server: String,
        name: String,
    },
    Space {
        subject_kind: String,
        subject_id: String,
        path: String,
    },
    Destination {
        destination: String,
    },
}

impl From<&AlertSubject> for SubjectJson {
    fn from(s: &AlertSubject) -> Self {
        match s {
            AlertSubject::Server(id) => Self::Server {
                server: id.to_string(),
            },
            AlertSubject::Plan { plan, server } => Self::Plan {
                plan: plan.to_string(),
                server: server.to_string(),
            },
            AlertSubject::Restore(id) => Self::Restore {
                restore: id.to_string(),
            },
            AlertSubject::Version { version, plan } => Self::Version {
                version: version.to_string(),
                plan: plan.to_string(),
            },
            AlertSubject::Container { server, name } => Self::Container {
                server: server.to_string(),
                name: name.clone(),
            },
            AlertSubject::Space { subject, path } => Self::Space {
                subject_kind: subject.kind().as_str().to_owned(),
                subject_id: subject.key(),
                path: path.to_string(),
            },
            AlertSubject::Destination(id) => Self::Destination {
                destination: id.to_string(),
            },
        }
    }
}

impl SubjectJson {
    pub(crate) fn into_domain(self) -> Result<AlertSubject, RepoError> {
        Ok(match self {
            Self::Server { server } => AlertSubject::Server(parse(&server)?),
            Self::Plan { plan, server } => AlertSubject::Plan {
                plan: parse(&plan)?,
                server: parse(&server)?,
            },
            Self::Restore { restore } => AlertSubject::Restore(parse(&restore)?),
            Self::Version { version, plan } => AlertSubject::Version {
                version: parse(&version)?,
                plan: parse(&plan)?,
            },
            Self::Container { server, name } => AlertSubject::Container {
                server: parse(&server)?,
                name,
            },
            Self::Space {
                subject_kind,
                subject_id,
                path,
            } => AlertSubject::Space {
                subject: subject_from(&subject_kind, &subject_id)?,
                path: valid(SpacePath::new(&path))?,
            },
            Self::Destination { destination } => AlertSubject::Destination(parse(&destination)?),
        })
    }
}

/// Every alert event (`kind` = its name).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
#[allow(clippy::enum_variant_names)] // the names of the domain events (`Alert…`)
pub(crate) enum AlertEventJson {
    AlertRaised {
        alert_id: String,
        alert_kind: String,
        severity: String,
        subject: SubjectJson,
        params: BTreeMap<String, String>,
        occurred_at: String,
    },
    AlertRepeated {
        alert_id: String,
        alert_kind: String,
        severity: String,
        subject: SubjectJson,
        params: BTreeMap<String, String>,
        count: u32,
        occurred_at: String,
    },
    AlertResolved {
        alert_id: String,
        alert_kind: String,
        subject: SubjectJson,
        by: String,
        occurred_at: String,
    },
    AlertsRead {
        alert_ids: Vec<String>,
        occurred_at: String,
    },
    AlertsCleared {
        alert_ids: Vec<String>,
        occurred_at: String,
    },
}

fn ids(raw: Vec<String>) -> Result<Vec<AlertId>, RepoError> {
    raw.iter().map(|id| parse(id)).collect()
}

impl From<&AlertEvent> for AlertEventJson {
    fn from(e: &AlertEvent) -> Self {
        match e {
            AlertEvent::AlertRaised {
                alert_id,
                kind,
                severity,
                subject,
                params,
                occurred_at,
            } => Self::AlertRaised {
                alert_id: alert_id.to_string(),
                alert_kind: kind.as_str().to_owned(),
                severity: severity.as_str().to_owned(),
                subject: subject.into(),
                params: params.clone(),
                occurred_at: ts(*occurred_at),
            },
            AlertEvent::AlertRepeated {
                alert_id,
                kind,
                severity,
                subject,
                params,
                count,
                occurred_at,
            } => Self::AlertRepeated {
                alert_id: alert_id.to_string(),
                alert_kind: kind.as_str().to_owned(),
                severity: severity.as_str().to_owned(),
                subject: subject.into(),
                params: params.clone(),
                count: *count,
                occurred_at: ts(*occurred_at),
            },
            AlertEvent::AlertResolved {
                alert_id,
                kind,
                subject,
                by,
                occurred_at,
            } => Self::AlertResolved {
                alert_id: alert_id.to_string(),
                alert_kind: kind.as_str().to_owned(),
                subject: subject.into(),
                by: by.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            AlertEvent::AlertsRead {
                alert_ids,
                occurred_at,
            } => Self::AlertsRead {
                alert_ids: alert_ids.iter().map(ToString::to_string).collect(),
                occurred_at: ts(*occurred_at),
            },
            AlertEvent::AlertsCleared {
                alert_ids,
                occurred_at,
            } => Self::AlertsCleared {
                alert_ids: alert_ids.iter().map(ToString::to_string).collect(),
                occurred_at: ts(*occurred_at),
            },
        }
    }
}

impl AlertEventJson {
    pub(crate) fn into_domain(self) -> Result<AlertEvent, RepoError> {
        Ok(match self {
            Self::AlertRaised {
                alert_id,
                alert_kind,
                severity,
                subject,
                params,
                occurred_at,
            } => AlertEvent::AlertRaised {
                alert_id: parse(&alert_id)?,
                kind: parse(&alert_kind)?,
                severity: parse(&severity)?,
                subject: subject.into_domain()?,
                params,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::AlertRepeated {
                alert_id,
                alert_kind,
                severity,
                subject,
                params,
                count,
                occurred_at,
            } => AlertEvent::AlertRepeated {
                alert_id: parse(&alert_id)?,
                kind: parse(&alert_kind)?,
                severity: parse(&severity)?,
                subject: subject.into_domain()?,
                params,
                count,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::AlertResolved {
                alert_id,
                alert_kind,
                subject,
                by,
                occurred_at,
            } => AlertEvent::AlertResolved {
                alert_id: parse(&alert_id)?,
                kind: parse(&alert_kind)?,
                subject: subject.into_domain()?,
                by: parse(&by)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::AlertsRead {
                alert_ids,
                occurred_at,
            } => AlertEvent::AlertsRead {
                alert_ids: ids(alert_ids)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::AlertsCleared {
                alert_ids,
                occurred_at,
            } => AlertEvent::AlertsCleared {
                alert_ids: ids(alert_ids)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
        })
    }
}
