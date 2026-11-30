//! Safe reading of a configuration file (SDD §9.5): size checked before parsing, no DTD (so
//! no external or custom entities: XXE and "billion laughs" are impossible), only the five
//! predefined entities and character references, bounded nesting, the namespace and the
//! version of the format checked. The XML becomes a small tree and then a
//! [`ConfigDocument`] of raw values (the application validates them).

use arka_application::ops::config::{
    AccessNode, AppearanceNode, BandwidthNode, BandwidthWindowNode, CONFIG_FORMAT_VERSION,
    CONFIG_NAMESPACE, ConditionsNode, ConfigDocument, DestinationNode, EncryptionNode, GfsNode,
    GroupNode, HookNode, ImageNode, MAX_CONFIG_BYTES, NotificationsNode, OptionsNode, QuotaNode,
    RemoteNode, RetentionNode, S3Node, ScheduleNode, SecretNode, ServerNode, SettingsNode,
    SourceNode, SourceVolumeNode, TargetNode, TaskNode, TunnelNode, VerificationNode, VolumeNode,
    WebDavNode,
};
use arka_application::ops::ports::ConfigFormatError;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

/// Deepest nesting accepted (the format needs 6).
const MAX_DEPTH: usize = 32;

fn malformed(reason: impl Into<String>) -> ConfigFormatError {
    ConfigFormatError::Malformed(reason.into())
}

/// An element of the file.
#[derive(Debug, Default)]
struct El {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<El>,
    text: String,
}

impl El {
    fn attr(&self, key: &str) -> Option<String> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    fn req(&self, key: &str) -> Result<String, ConfigFormatError> {
        self.attr(key)
            .ok_or_else(|| malformed(format!("<{}> without the attribute {key}", self.name)))
    }

    fn child(&self, name: &str) -> Option<&El> {
        self.children.iter().find(|c| c.name == name)
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a El> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The texts of `<wrapper><item>…</item></wrapper>`.
    fn texts(&self, wrapper: &str, item: &str) -> Vec<String> {
        self.child(wrapper)
            .map(|w| w.all(item).map(|i| i.text.trim().to_owned()).collect())
            .unwrap_or_default()
    }
}

fn start(e: &BytesStart<'_>) -> Result<El, ConfigFormatError> {
    let name = e.local_name().as_ref().to_owned();
    let mut attrs = Vec::new();
    for attr in e.attributes().with_checks(true) {
        let attr = attr.map_err(|e| malformed(e.to_string()))?;
        let key = attr.key.as_ref().to_owned();
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|e| malformed(format!("attribute {key}: {e}")))?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(El {
        name,
        attrs,
        ..El::default()
    })
}

/// The predefined entities of XML; anything else is refused (there is no DTD to define it).
fn predefined(name: &str) -> Option<&'static str> {
    match name {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        _ => None,
    }
}

/// Parses the XML into a tree.
fn tree(xml: &str) -> Result<El, ConfigFormatError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    reader.config_mut().check_end_names = true;
    let mut stack: Vec<El> = Vec::new();
    let mut root: Option<El> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| malformed(format!("at byte {}: {e}", reader.buffer_position())))?;
        match event {
            Event::DocType(_) => {
                return Err(malformed(
                    "a DTD is not allowed (entities and external references are refused)",
                ));
            }
            Event::Start(e) => {
                if root.is_some() {
                    return Err(malformed("content after the root element"));
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(malformed("too deeply nested"));
                }
                stack.push(start(&e)?);
            }
            Event::End(_) => {
                let done = stack.pop().ok_or_else(|| malformed("unbalanced end tag"))?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None => root = Some(done),
                }
            }
            Event::Text(t) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&t.xml10_content());
                } else if !t.xml10_content().trim().is_empty() {
                    return Err(malformed("text outside the root element"));
                }
            }
            Event::CData(c) => {
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(c.into_inner().as_ref());
                }
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref() {
                    Ok(Some(c)) => c.to_string(),
                    Ok(None) => predefined(r.as_ref())
                        .ok_or_else(|| {
                            malformed(format!(
                                "the entity &{}; is not allowed",
                                r.as_ref() as &str
                            ))
                        })?
                        .to_owned(),
                    Err(e) => return Err(malformed(e.to_string())),
                };
                if let Some(current) = stack.last_mut() {
                    current.text.push_str(&resolved);
                }
            }
            Event::Empty(_) => return Err(malformed("unexpected empty element")),
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
            Event::Eof => break,
        }
    }
    if !stack.is_empty() {
        return Err(malformed("the document ends inside an element"));
    }
    root.ok_or_else(|| malformed("empty document"))
}

fn appearance(el: &El) -> Option<AppearanceNode> {
    el.child("appearance").map(|a| AppearanceNode {
        color: a.attr("color"),
        icon: a.attr("icon"),
    })
}

fn secrets(el: &El) -> Vec<SecretNode> {
    el.all("secret")
        .map(|s| SecretNode {
            name: s.attr("ref").unwrap_or_default(),
            value: Some(s.text.trim().to_owned()).filter(|v| !v.is_empty()),
        })
        .collect()
}

fn access(el: &El) -> Result<AccessNode, ConfigFormatError> {
    let mut secrets = secrets(el);
    let tunnel = el.child("tunnel").map(|t| {
        secrets.extend(self::secrets(t));
        TunnelNode {
            via: t.attr("via"),
            credentials: t.attr("credentials"),
            db_host: t.attr("db-host"),
            host: t.attr("host"),
            port: t.attr("port"),
            user: t.attr("user"),
            auth: t.attr("auth"),
            key_path: t.attr("key-path"),
            host_key: t.attr("host-key"),
        }
    });
    Ok(AccessNode {
        kind: el.req("kind")?,
        port: el.attr("port"),
        user: el.attr("user"),
        tls: el.attr("tls"),
        security: el.attr("security"),
        auth: el.attr("auth"),
        key_path: el.attr("key-path"),
        host_key: el.attr("host-key"),
        certificate: el.attr("certificate"),
        transport: el.attr("transport"),
        socket: el.attr("socket"),
        monitoring: el.attr("monitoring"),
        tunnel,
        secrets,
        auth_source: el.attr("auth-source"),
        folder: el.attr("folder"),
        credentials: el.attr("credentials"),
        volume_uuid: el.attr("volume-uuid"),
        volume_root: el.attr("volume-root"),
        volume_label: el.attr("volume-label"),
    })
}

fn server(el: &El) -> Result<ServerNode, ConfigFormatError> {
    Ok(ServerNode {
        id: el.req("id")?,
        name: el.req("name")?,
        host: el.req("host")?,
        group: el.attr("group"),
        appearance: appearance(el),
        tags: el.texts("tags", "tag"),
        accesses: el.all("access").map(access).collect::<Result<_, _>>()?,
        bandwidth: bandwidth(el)?,
    })
}

/// `<bandwidth upload download apply-to-databases><window days from to upload download/>`.
fn bandwidth(el: &El) -> Result<Option<BandwidthNode>, ConfigFormatError> {
    el.child("bandwidth")
        .map(|b| -> Result<BandwidthNode, ConfigFormatError> {
            Ok(BandwidthNode {
                upload: b.attr("upload"),
                download: b.attr("download"),
                apply_to_databases: b.attr("apply-to-databases"),
                windows: b
                    .all("window")
                    .map(|w| -> Result<BandwidthWindowNode, ConfigFormatError> {
                        Ok(BandwidthWindowNode {
                            days: w.req("days")?,
                            from: w.req("from")?,
                            to: w.req("to")?,
                            upload: w.attr("upload"),
                            download: w.attr("download"),
                        })
                    })
                    .collect::<Result<_, _>>()?,
            })
        })
        .transpose()
}

fn retention(r: Option<&El>) -> RetentionNode {
    RetentionNode {
        keep_last: r.and_then(|r| r.attr("keep-last")),
        keep_within_days: r.and_then(|r| r.attr("keep-within-days")),
        max_total_bytes: r.and_then(|r| r.attr("max-total-bytes")),
        min_keep: r.and_then(|r| r.attr("min-keep")),
        gfs: r.and_then(|r| r.child("gfs")).map(|g| GfsNode {
            daily: g.attr("daily"),
            weekly: g.attr("weekly"),
            monthly: g.attr("monthly"),
            yearly: g.attr("yearly"),
        }),
    }
}

fn hook(el: &El) -> Result<HookNode, ConfigFormatError> {
    Ok(HookNode {
        program: el.req("program")?,
        // Arguments keep their spaces: they are passed as they are.
        args: el.all("arg").map(|a| a.text.clone()).collect(),
        timeout_s: el.attr("timeout-s"),
        on_failure: el.attr("on-failure"),
    })
}

fn conditions(el: &El) -> ConditionsNode {
    ConditionsNode {
        ac_power_only: el.attr("ac-power-only"),
        avoid_metered: el.attr("avoid-metered"),
        ssids: el.all("ssid").map(|s| s.text.clone()).collect(),
        wake_for_copies: el.attr("wake-for-copies"),
    }
}

fn secret_child(el: &El, name: &str) -> Option<SecretNode> {
    secrets(el).into_iter().find(|s| s.name == name)
}

fn destination(el: &El) -> Result<DestinationNode, ConfigFormatError> {
    Ok(DestinationNode {
        id: el.req("id")?,
        name: el.req("name")?,
        kind: el.req("kind")?,
        enabled: el.attr("enabled"),
        volume: el
            .child("volume")
            .map(|v| -> Result<VolumeNode, ConfigFormatError> {
                Ok(VolumeNode {
                    uuid: v.req("uuid")?,
                    root: v.attr("root"),
                    share: v.attr("share"),
                })
            })
            .transpose()?,
        remote: el
            .child("remote")
            .map(|r| -> Result<RemoteNode, ConfigFormatError> {
                Ok(RemoteNode {
                    host: r.req("host")?,
                    root: r.req("root")?,
                    access: access(
                        r.child("access")
                            .ok_or_else(|| malformed("<remote> without <access>"))?,
                    )?,
                })
            })
            .transpose()?,
        s3: el
            .child("s3")
            .map(|s| -> Result<S3Node, ConfigFormatError> {
                Ok(S3Node {
                    provider: s.req("provider")?,
                    endpoint: s.attr("endpoint"),
                    region: s.req("region")?,
                    bucket: s.req("bucket")?,
                    prefix: s.attr("prefix"),
                    path_style: s.attr("path-style"),
                    access_key: s.req("access-key")?,
                    secret: secret_child(s, "secret-key"),
                })
            })
            .transpose()?,
        webdav: el
            .child("webdav")
            .map(|w| -> Result<WebDavNode, ConfigFormatError> {
                Ok(WebDavNode {
                    url: w.req("url")?,
                    root: w.attr("root"),
                    user: w.req("user")?,
                    secret: secret_child(w, "password"),
                })
            })
            .transpose()?,
        encryption: el
            .child("encryption")
            .map(|e| -> Result<EncryptionNode, ConfigFormatError> {
                Ok(EncryptionNode {
                    recipient: e.req("recipient")?,
                    key: e.req("key")?,
                    previous: e
                        .all("previous")
                        .map(|p| Ok((p.req("key")?, p.req("recipient")?)))
                        .collect::<Result<_, ConfigFormatError>>()?,
                })
            })
            .transpose()?,
        quota: el
            .child("quota")
            .map(|q| -> Result<QuotaNode, ConfigFormatError> {
                Ok(QuotaNode {
                    max_bytes: q.req("max-bytes")?,
                    when_full: q.attr("when-full"),
                    warn_at_percent: q.attr("warn-at-percent"),
                })
            })
            .transpose()?,
        bandwidth: bandwidth(el)?,
    })
}

fn task(el: &El) -> Result<TaskNode, ConfigFormatError> {
    let source = el
        .child("source")
        .ok_or_else(|| malformed("<task> without <source>"))?;
    let tables = source.child("tables");
    let schedule = el.child("schedule");
    let retention_el = el.child("retention");
    let options = el.child("options");
    Ok(TaskNode {
        id: el.req("id")?,
        server: el.req("server")?,
        name: el.req("name")?,
        enabled: el.attr("enabled"),
        misfire: el.attr("misfire"),
        folder: el.attr("folder"),
        source: SourceNode {
            kind: source.req("kind")?,
            access: source.req("access")?,
            database: source.attr("database"),
            tables_mode: tables.and_then(|t| t.attr("mode")),
            tables: tables
                .map(|t| t.all("table").map(|i| i.text.trim().to_owned()).collect())
                .unwrap_or_default(),
            exclude_data: source.texts("exclude-data", "table"),
            root: source.attr("root"),
            include: source.texts("include", "glob"),
            exclude: source.texts("exclude", "glob"),
            follow_symlinks: source.attr("follow-symlinks"),
            preserve_metadata: source.attr("preserve-metadata"),
            respect_arkaignore: source.attr("respect-arkaignore"),
            respect_gitignore: source.attr("respect-gitignore"),
            file: source.attr("file"),
            docker_volume: source.attr("docker-volume"),
            pause_containers: source.attr("pause-containers"),
            volume: source
                .child("volume")
                .map(|v| -> Result<SourceVolumeNode, ConfigFormatError> {
                    Ok(SourceVolumeNode {
                        uuid: v.req("uuid")?,
                        root: v.attr("root"),
                        label: v.attr("label"),
                    })
                })
                .transpose()?,
        },
        schedule: ScheduleNode {
            kind: schedule
                .and_then(|s| s.attr("kind"))
                .unwrap_or_else(|| "manual".to_owned()),
            expression: schedule.and_then(|s| s.attr("expression")),
            every_secs: schedule.and_then(|s| s.attr("every-secs")),
            when_connected_min_secs: schedule
                .and_then(|s| s.child("when-connected"))
                .map(|w| w.req("min-interval-secs"))
                .transpose()?,
        },
        retention: retention(retention_el),
        options: OptionsNode {
            compression: options.and_then(|o| o.attr("compression")),
            level: options.and_then(|o| o.attr("level")),
            retries: options.and_then(|o| o.attr("retries")),
            connect_timeout_s: options.and_then(|o| o.attr("connect-timeout-s")),
            run_timeout_s: options.and_then(|o| o.attr("run-timeout-s")),
        },
        targets: el
            .child("targets")
            .map(|t| {
                t.all("target")
                    .map(|target| {
                        Ok(TargetNode {
                            destination: target.req("destination")?,
                            role: target.req("role")?,
                            retention: target.child("retention").map(|r| retention(Some(r))),
                        })
                    })
                    .collect::<Result<Vec<_>, ConfigFormatError>>()
            })
            .transpose()?
            .unwrap_or_default(),
        hook_before: el
            .child("hooks")
            .and_then(|h| h.child("before"))
            .map(hook)
            .transpose()?,
        hook_after: el
            .child("hooks")
            .and_then(|h| h.child("after"))
            .map(hook)
            .transpose()?,
        conditions: el.child("conditions").map(conditions),
    })
}

fn settings(el: &El) -> SettingsNode {
    SettingsNode {
        max_concurrent_runs: el.attr("max-concurrent-runs"),
        max_runs_per_server: el.attr("max-runs-per-server"),
        default_min_keep: el.attr("default-min-keep"),
        run_log_retention_days: el.attr("run-log-retention-days"),
        server_limits: el
            .all("server-limit")
            .filter_map(|l| Some((l.attr("server")?, l.attr("limit")?)))
            .collect(),
        notifications: el.child("notifications").map(|n| NotificationsNode {
            run_failed: n.attr("run-failed"),
            restore_failed: n.attr("restore-failed"),
            low_space: n.attr("low-space"),
            host_key_changed: n.attr("host-key-changed"),
            verification_failed: n.attr("verification-failed"),
            run_succeeded: n.attr("run-succeeded"),
            webhook: n
                .child("webhook")
                .and_then(|w| secrets(w).into_iter().find(|s| s.name == "url")),
        }),
        verification: el.child("verification").map(|v| VerificationNode {
            enabled: v.attr("enabled"),
            every_days: v.attr("every-days"),
            window_start_hour: v.attr("window-start-hour"),
            window_end_hour: v.attr("window-end-hour"),
        }),
        conditions: el.child("conditions").map(conditions),
    }
}

/// Parses a configuration file (see the module docs).
pub(crate) fn read(xml: &str) -> Result<ConfigDocument, ConfigFormatError> {
    if xml.len() > MAX_CONFIG_BYTES {
        return Err(ConfigFormatError::TooLarge {
            bytes: xml.len(),
            limit: MAX_CONFIG_BYTES,
        });
    }
    let root = tree(xml)?;
    if root.name != "arka-config" {
        return Err(malformed(format!("the root element is <{}>", root.name)));
    }
    if root.attr("xmlns").as_deref() != Some(CONFIG_NAMESPACE) {
        return Err(malformed("not an Arka configuration (namespace)"));
    }
    let raw_version = root.req("version")?;
    let version: u32 = raw_version
        .trim()
        .parse()
        .map_err(|_| malformed(format!("version '{raw_version}'")))?;
    if version > CONFIG_FORMAT_VERSION || version == 0 {
        return Err(ConfigFormatError::UnsupportedVersion(raw_version));
    }
    let images = root
        .child("images")
        .map(|imgs| {
            imgs.all("image")
                .map(|i| {
                    let compact: String = i.text.chars().filter(|c| !c.is_whitespace()).collect();
                    Ok(ImageNode {
                        sha256: i.req("sha256")?,
                        mime: i.attr("mime").unwrap_or_else(|| "image/png".to_owned()),
                        bytes: STANDARD
                            .decode(compact)
                            .map_err(|e| malformed(format!("image: {e}")))?,
                    })
                })
                .collect::<Result<Vec<_>, ConfigFormatError>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(ConfigDocument {
        version,
        exported_at: root.attr("exported-at"),
        app_version: root.attr("app-version"),
        sealed_key: root.child("encryption").and_then(|e| e.attr("key")),
        groups: root
            .child("groups")
            .map(|g| {
                g.all("group")
                    .map(|el| {
                        Ok(GroupNode {
                            id: el.req("id")?,
                            name: el.req("name")?,
                            position: el.attr("position"),
                            appearance: appearance(el),
                        })
                    })
                    .collect::<Result<Vec<_>, ConfigFormatError>>()
            })
            .transpose()?
            .unwrap_or_default(),
        servers: root
            .child("servers")
            .map(|s| s.all("server").map(server).collect::<Result<Vec<_>, _>>())
            .transpose()?
            .unwrap_or_default(),
        destinations: root
            .child("destinations")
            .map(|d| {
                d.all("destination")
                    .map(destination)
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default(),
        tasks: root
            .child("tasks")
            .map(|t| t.all("task").map(task).collect::<Result<Vec<_>, _>>())
            .transpose()?
            .unwrap_or_default(),
        settings: root.child("settings").map(settings),
        images,
    })
}
