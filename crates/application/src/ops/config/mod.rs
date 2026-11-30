//! Export and import of the configuration in XML (SDD §9.5, RF-22b).

mod bandwidth;
mod destinations;
pub mod document;
pub(crate) mod export;
pub(crate) mod import;
mod values;

pub use document::{
    AccessNode, AppearanceNode, BandwidthNode, BandwidthWindowNode, CONFIG_FORMAT_VERSION,
    CONFIG_NAMESPACE, ConditionsNode, ConfigDocument, DestinationNode, EncryptionNode, GfsNode,
    GroupNode, HookNode, ImageNode, MAX_CONFIG_BYTES, NotificationsNode, OptionsNode, QuotaNode,
    RemoteNode, RetentionNode, S3Node, SEAL_SCHEME, ScheduleNode, SecretNode, ServerNode,
    SettingsNode, SourceNode, SourceVolumeNode, TargetNode, TaskNode, TunnelNode, VerificationNode,
    VolumeNode, WebDavNode,
};
pub use export::SecretsMode;

use crate::error::{AppError, ConfigProblem};
use crate::ops::ports::{CipherError, ConfigFormatError};

impl From<ConfigFormatError> for AppError {
    fn from(e: ConfigFormatError) -> Self {
        Self::Config(match e {
            ConfigFormatError::TooLarge { bytes, .. } => ConfigProblem::TooLarge { bytes },
            ConfigFormatError::Malformed(m) => ConfigProblem::Malformed(m),
            ConfigFormatError::UnsupportedVersion(v) => ConfigProblem::UnsupportedVersion(v),
        })
    }
}

impl From<CipherError> for AppError {
    fn from(e: CipherError) -> Self {
        match e {
            CipherError::WrongPassword => Self::Config(ConfigProblem::WrongPassword),
            CipherError::Malformed(m) => Self::Config(ConfigProblem::Malformed(m)),
            CipherError::Internal(m) => Self::Internal(m),
        }
    }
}

#[cfg(test)]
mod tests;
