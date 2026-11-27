//! The configuration file in XML (SDD §9.5): [`XmlConfigCodec`] writes and safely reads it
//! (schema in `docs/schema/arka-config-1.xsd`), [`AgeConfigCipher`] seals its secrets.

mod cipher;
mod read;
mod write;

use arka_application::ops::config::ConfigDocument;
use arka_application::ops::ports::{ConfigCodec, ConfigFormatError};

pub use cipher::AgeConfigCipher;

/// [`ConfigCodec`] over `quick-xml` (reading) and a fixed writer.
#[derive(Debug, Clone, Copy, Default)]
pub struct XmlConfigCodec;

impl ConfigCodec for XmlConfigCodec {
    fn encode(&self, document: &ConfigDocument) -> Result<String, ConfigFormatError> {
        Ok(write::write(document))
    }

    fn decode(&self, xml: &str) -> Result<ConfigDocument, ConfigFormatError> {
        read::read(xml)
    }
}

#[cfg(test)]
mod tests;
