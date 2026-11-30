//! The destinations of a configuration file (SDD §6.11, §9.5): validated with the
//! constructors of the domain, matched with the destinations of this Arka (by id, by place
//! or by name) and rebuilt for the id they take here (their secret references derive from
//! it, like those of an access).

use arka_domain::DomainError;
use arka_domain::inventory::{Host, SecretRef, Username};
use arka_domain::shared::{ByteSize, DestinationId, ServerId};
use arka_domain::storage::{
    AccessKeyId, AgeRecipient, BucketName, Destination, DestinationKind, DestinationLocation,
    DestinationName, DestinationQuota, HttpsUrl, KeyId, QuotaPolicy, RelativePath, S3Provider,
    S3Region, ShareUrl, VolumeUuid,
};
use arka_domain::tasks::RemotePath;
use chrono::{DateTime, Utc};

use super::document::{DestinationNode, SecretNode};
use super::export::S3_SECRET;
use super::import::{NeededSecret, build_access};
use super::values::{boolean, invalid, number};

/// Where a destination keeps its versions, as a comparable key: two destinations with the
/// same place are the same destination (a recovered Arka finds the one it is opening).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place(String);

impl Place {
    pub(crate) fn of(location: &DestinationLocation) -> Self {
        Self(match location {
            DestinationLocation::ThisMac => "thisMac".to_owned(),
            DestinationLocation::Volume { volume, root, .. } => {
                format!("volume:{}:{}", volume.as_str(), root.as_str())
            }
            DestinationLocation::Remote { host, access, root } => format!(
                "remote:{}:{}:{}:{}",
                access.kind().as_str(),
                host.to_string().to_lowercase(),
                access.port().map_or(0, |p| p.get()),
                root.as_str()
            ),
            DestinationLocation::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                ..
            } => format!(
                "s3:{}:{}:{}",
                endpoint
                    .as_ref()
                    .map_or_else(|| region.as_str().to_owned(), ToString::to_string),
                bucket.as_str(),
                prefix.as_str()
            ),
            DestinationLocation::WebDav { url, root, .. } => {
                format!("webdav:{url}:{}", root.as_str())
            }
        })
    }
}

/// The public data of the encryption of a destination.
#[derive(Debug, Clone)]
pub(crate) struct EncryptionDraft {
    pub recipient: AgeRecipient,
    pub key: KeyId,
    pub previous: Vec<(KeyId, AgeRecipient)>,
}

/// A destination of the file, validated.
#[derive(Debug, Clone)]
pub(crate) struct DestinationDraft {
    pub name: DestinationName,
    pub kind: DestinationKind,
    /// The location is rebuilt from it for the id the destination takes here.
    pub node: DestinationNode,
    pub encryption: Option<EncryptionDraft>,
    pub quota: Option<DestinationQuota>,
    /// Its speed limit (SDD §10.17).
    pub bandwidth: Option<arka_domain::shared::BandwidthPolicy>,
    pub enabled: bool,
    /// `None` for *Este Mac* (its folder is a path of each computer).
    pub place: Option<Place>,
    /// The volume of a volume destination (a task never copies its source into it).
    pub volume: Option<VolumeUuid>,
}

fn relative(raw: Option<&String>) -> Result<RelativePath, DomainError> {
    RelativePath::new(raw.map(String::as_str).unwrap_or_default())
}

/// The secret of a cloud destination: `arka/<id>/<kind>/<purpose>`, as the wizard stores it.
fn cloud_secret(
    id: DestinationId,
    kind: &str,
    purpose: &str,
    name: &str,
    needed: &mut Vec<NeededSecret>,
) -> Result<SecretRef, DomainError> {
    let reference = SecretRef::new(format!("arka/{id}/{kind}/{purpose}"))?;
    needed.push(NeededSecret {
        reference: reference.clone(),
        name: name.to_owned(),
    });
    Ok(reference)
}

/// The location of `node` for the destination `id`, and the secrets it needs.
pub(crate) fn build_location(
    node: &DestinationNode,
    kind: DestinationKind,
    id: DestinationId,
) -> Result<(DestinationLocation, Vec<NeededSecret>), DomainError> {
    let mut needed = Vec::new();
    let location = match kind {
        DestinationKind::ThisMac => DestinationLocation::ThisMac,
        DestinationKind::ExternalDisk
        | DestinationKind::UsbStick
        | DestinationKind::NetworkShare => {
            let v = node
                .volume
                .as_ref()
                .ok_or_else(|| invalid("volume", "is required"))?;
            DestinationLocation::Volume {
                volume: VolumeUuid::new(&v.uuid)?,
                root: relative(v.root.as_ref())?,
                share: v
                    .share
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(ShareUrl::new)
                    .transpose()?,
            }
        }
        DestinationKind::Sftp | DestinationKind::Ftp => {
            let r = node
                .remote
                .as_ref()
                .ok_or_else(|| invalid("remote", "is required"))?;
            // Its secret references derive from the destination id, like the wizard does.
            let (access, secrets) = build_access(&r.access, ServerId::from_uuid(*id.as_uuid()))?;
            needed = secrets;
            DestinationLocation::Remote {
                host: Host::parse(&r.host)?,
                access,
                root: RemotePath::new(&r.root)?,
            }
        }
        DestinationKind::S3Compatible => {
            let s = node
                .s3
                .as_ref()
                .ok_or_else(|| invalid("s3", "is required"))?;
            let bucket = BucketName::new(&s.bucket)?;
            DestinationLocation::S3 {
                provider: S3Provider::parse(s.provider.trim())?,
                endpoint: s
                    .endpoint
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                    .map(HttpsUrl::new)
                    .transpose()?,
                region: S3Region::new(&s.region)?,
                // Dots or capitals in the name break virtual-hosted URLs.
                path_style: boolean("path-style", s.path_style.as_ref())?.unwrap_or(false)
                    || !bucket.dns_safe(),
                bucket,
                prefix: relative(s.prefix.as_ref())?,
                access_key: AccessKeyId::new(&s.access_key)?,
                secret: cloud_secret(id, "s3", "secret", S3_SECRET, &mut needed)?,
            }
        }
        DestinationKind::WebDav => {
            let w = node
                .webdav
                .as_ref()
                .ok_or_else(|| invalid("webdav", "is required"))?;
            DestinationLocation::WebDav {
                url: HttpsUrl::new(&w.url)?,
                root: relative(w.root.as_ref())?,
                user: Username::new(&w.user)?,
                secret: cloud_secret(id, "webdav", "password", "password", &mut needed)?,
            }
        }
    };
    location.check_kind(kind)?;
    Ok((location, needed))
}

/// The sealed value of the secret `name` of a destination, if it travelled.
pub(crate) fn secret_value<'a>(node: &'a DestinationNode, name: &str) -> Option<&'a str> {
    let from = |s: &'a Option<SecretNode>| s.as_ref().and_then(|s| s.value.as_deref());
    if let Some(r) = &node.remote {
        return r
            .access
            .secrets
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.value.as_deref());
    }
    if let Some(s) = &node.s3 {
        return from(&s.secret);
    }
    if let Some(w) = &node.webdav {
        return from(&w.secret);
    }
    None
}

/// How many sealed secrets the destination carries.
pub(crate) fn secret_count(node: &DestinationNode) -> u32 {
    let mut n = 0;
    if let Some(r) = &node.remote {
        n += r
            .access
            .secrets
            .iter()
            .filter(|s| s.value.is_some())
            .count();
    }
    for s in [
        node.s3.as_ref().and_then(|s| s.secret.as_ref()),
        node.webdav.as_ref().and_then(|w| w.secret.as_ref()),
    ]
    .into_iter()
    .flatten()
    {
        n += usize::from(s.value.is_some());
    }
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Validates a destination of the file.
pub(crate) fn destination_draft(
    node: &DestinationNode,
    now: DateTime<Utc>,
) -> Result<DestinationDraft, DomainError> {
    let name = DestinationName::new(&node.name)?;
    let kind = DestinationKind::parse(node.kind.trim())?;
    let probe = DestinationId::new();
    let (location, _) = build_location(node, kind, probe)?;
    let place = (kind != DestinationKind::ThisMac).then(|| Place::of(&location));
    let volume = location.volume().cloned();
    if kind != DestinationKind::ThisMac {
        // The invariants of the aggregate.
        Destination::add(probe, name.clone(), kind, location, now)?;
    }
    let encryption = node
        .encryption
        .as_ref()
        .map(|e| -> Result<EncryptionDraft, DomainError> {
            Ok(EncryptionDraft {
                recipient: AgeRecipient::new(&e.recipient)?,
                key: KeyId::new(&e.key)?,
                previous: e
                    .previous
                    .iter()
                    .map(|(k, r)| Ok((KeyId::new(k)?, AgeRecipient::new(r)?)))
                    .collect::<Result<_, DomainError>>()?,
            })
        })
        .transpose()?;
    let quota = node
        .quota
        .as_ref()
        .map(|q| -> Result<DestinationQuota, DomainError> {
            let max = number::<u64>("max-bytes", Some(&q.max_bytes))?
                .ok_or_else(|| invalid("max-bytes", "is required"))?;
            DestinationQuota::new(
                ByteSize::new(max),
                q.when_full
                    .as_deref()
                    .map(|w| QuotaPolicy::parse(w.trim()))
                    .transpose()?
                    .unwrap_or_default(),
                number::<u8>("warn-at-percent", q.warn_at_percent.as_ref())?
                    .unwrap_or(DestinationQuota::DEFAULT_WARN_AT),
            )
        })
        .transpose()?;
    let enabled = boolean("enabled", node.enabled.as_ref())?.unwrap_or(true);
    if kind == DestinationKind::ThisMac && !enabled {
        return Err(DomainError::DefaultDestination);
    }
    Ok(DestinationDraft {
        name,
        kind,
        node: node.clone(),
        encryption,
        quota,
        bandwidth: node
            .bandwidth
            .as_ref()
            .map(super::bandwidth::policy)
            .transpose()?
            .flatten(),
        enabled,
        place,
        volume,
    })
}
