//! A tiny XML tree for the answers of S3 and WebDAV (`quick-xml`, no DTD, no entities beyond
//! the predefined ones). Names are local (namespace prefixes dropped: `d:href` → `href`).

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::common::{EngineError, Result};

/// Deepest nesting accepted.
const MAX_DEPTH: usize = 32;

/// An element: its local name, its text and its children.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    /// The first child named `name`.
    #[must_use]
    pub fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Every child named `name`.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The text of the first child named `name`.
    #[must_use]
    pub fn text_of(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.as_str())
    }

    /// The first descendant named `name` (depth first).
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&Self> {
        for c in &self.children {
            if c.name == name {
                return Some(c);
            }
            if let Some(found) = c.find(name) {
                return Some(found);
            }
        }
        None
    }
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_owned()
}

/// Parses `bytes` into its root element.
pub fn parse(bytes: &[u8]) -> Result<Element> {
    let bad = |e: &dyn std::fmt::Display| EngineError::Protocol(format!("xml: {e}"));
    let text = String::from_utf8_lossy(bytes);
    let mut reader = Reader::from_str(&text);
    reader.config_mut().check_end_names = true;
    let mut stack: Vec<Element> = vec![Element::default()];
    loop {
        match reader.read_event().map_err(|e| bad(&e))? {
            Event::Start(e) => {
                if stack.len() > MAX_DEPTH {
                    return Err(EngineError::Protocol("xml: too deep".into()));
                }
                stack.push(Element {
                    name: local(e.name().as_ref()),
                    ..Element::default()
                });
            }
            Event::Empty(e) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Element {
                        name: local(e.name().as_ref()),
                        ..Element::default()
                    });
                }
            }
            Event::End(_) => {
                let mut done = stack
                    .pop()
                    .ok_or_else(|| EngineError::Protocol("xml: unbalanced".into()))?;
                done.text = done.text.trim().to_owned();
                match stack.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None => return Err(EngineError::Protocol("xml: unbalanced".into())),
                }
            }
            Event::Text(t) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(t.into_inner().as_ref());
                }
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref() {
                    Ok(Some(c)) => c.to_string(),
                    Ok(None) => {
                        let name: &str = r.as_ref();
                        match name {
                            "amp" => "&".to_owned(),
                            "lt" => "<".to_owned(),
                            "gt" => ">".to_owned(),
                            "quot" => "\"".to_owned(),
                            "apos" => "'".to_owned(),
                            other => return Err(bad(&format!("unknown entity &{other};"))),
                        }
                    }
                    Err(e) => return Err(bad(&e)),
                };
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&resolved);
                }
            }
            Event::DocType(_) => return Err(EngineError::Protocol("xml: DTD refused".into())),
            Event::Eof => break,
            _ => {}
        }
    }
    let mut document = stack
        .pop()
        .ok_or_else(|| EngineError::Protocol("xml: empty".into()))?;
    document
        .children
        .pop()
        .ok_or_else(|| EngineError::Protocol("xml: no root element".into()))
}

/// Escapes text for an XML body.
#[must_use]
pub fn escape(text: &str) -> String {
    quick_xml::escape::escape(text).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_namespaced_answers() {
        let xml = br#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/a%20b/</d:href>
<d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype>
<d:quota-available-bytes>1000</d:quota-available-bytes></d:prop>
<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        let root = parse(xml).unwrap();
        assert_eq!(root.name, "multistatus");
        let r = root.child("response").unwrap();
        assert_eq!(r.text_of("href"), Some("/dav/a%20b/"));
        assert!(r.find("collection").is_some());
        assert_eq!(
            r.find("quota-available-bytes").map(|e| e.text.as_str()),
            Some("1000")
        );
        let s3 =
            parse(b"<Error><Code>NoSuchKey</Code><Message>a &amp; b</Message></Error>").unwrap();
        assert_eq!(s3.text_of("Message"), Some("a & b"));
    }

    #[test]
    fn refuses_dtds_and_garbage() {
        assert!(parse(b"<!DOCTYPE x [<!ENTITY e \"boom\">]><x>&e;</x>").is_err());
        assert!(parse(b"").is_err());
        assert!(parse(b"<a><b></a>").is_err());
    }
}
