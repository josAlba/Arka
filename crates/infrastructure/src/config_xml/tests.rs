#![allow(clippy::unwrap_used)]

use arka_application::ops::config::{
    AccessNode, AppearanceNode, BandwidthNode, BandwidthWindowNode, CONFIG_NAMESPACE,
    ConditionsNode, ConfigDocument, DestinationNode, EncryptionNode, GfsNode, GroupNode, HookNode,
    ImageNode, MAX_CONFIG_BYTES, NotificationsNode, OptionsNode, QuotaNode, RemoteNode,
    RetentionNode, S3Node, ScheduleNode, SecretNode, ServerNode, SettingsNode, SourceNode,
    SourceVolumeNode, TargetNode, TaskNode, TunnelNode, VerificationNode, VolumeNode, WebDavNode,
};
use arka_application::ops::ports::{CipherError, ConfigCipher, ConfigCodec, ConfigFormatError};
use pretty_assertions::assert_eq;
use secrecy::{ExposeSecret, SecretString};

use super::{AgeConfigCipher, XmlConfigCodec};

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

/// A document that uses every element and attribute of the format.
fn document() -> ConfigDocument {
    ConfigDocument {
        version: 1,
        exported_at: s("2026-11-27T03:00:00Z"),
        app_version: s("0.1.0"),
        sealed_key: s("YWdlLWtleQ=="),
        groups: vec![GroupNode {
            id: "g1".into(),
            name: "Producción & <clientes> \"VIP\"".into(),
            position: s("0"),
            appearance: Some(AppearanceNode {
                color: s("identity-4"),
                icon: s("img:abc"),
            }),
        }],
        servers: vec![ServerNode {
            id: "s1".into(),
            name: "web-01".into(),
            host: "10.0.0.12".into(),
            group: s("g1"),
            appearance: Some(AppearanceNode {
                color: s("hue:212"),
                icon: s("lib:store"),
            }),
            tags: vec!["tienda".into(), "línea\tdos".into()],
            accesses: vec![
                AccessNode {
                    kind: "mysql".into(),
                    port: s("3306"),
                    user: s("backup"),
                    tls: s("required"),
                    tunnel: Some(TunnelNode {
                        host: s("bastion.example.com"),
                        port: s("2222"),
                        user: s("jump"),
                        auth: s("privateKey"),
                        key_path: s("~/.ssh/id_ed25519"),
                        host_key: s("SHA256:abc"),
                        ..TunnelNode::default()
                    }),
                    secrets: vec![
                        SecretNode {
                            name: "password".into(),
                            value: s("c2VhbGVk"),
                        },
                        SecretNode {
                            name: "tunnel-passphrase".into(),
                            value: None,
                        },
                    ],
                    ..AccessNode::default()
                },
                AccessNode {
                    kind: "docker".into(),
                    transport: s("ssh"),
                    port: s("22"),
                    user: s("root"),
                    auth: s("password"),
                    socket: s("/var/run/docker.sock"),
                    monitoring: s("always"),
                    host_key: s("SHA256:def"),
                    secrets: vec![SecretNode {
                        name: "password".into(),
                        value: None,
                    }],
                    ..AccessNode::default()
                },
                AccessNode {
                    kind: "local".into(),
                    ..AccessNode::default()
                },
            ],
            bandwidth: Some(BandwidthNode {
                upload: None,
                download: s("2000000"),
                apply_to_databases: s("true"),
                windows: vec![BandwidthWindowNode {
                    days: "mon,tue,wed,thu,fri".into(),
                    from: "08:00".into(),
                    to: "20:00".into(),
                    upload: s("1000000"),
                    download: None,
                }],
            }),
        }],
        tasks: vec![
            TaskNode {
                id: "t1".into(),
                server: "s1".into(),
                name: "shop (MySQL)".into(),
                enabled: s("true"),
                misfire: s("runOnce"),
                folder: s("web-01/db-shop"),
                source: SourceNode {
                    kind: "database".into(),
                    access: "mysql".into(),
                    database: s("shop"),
                    tables_mode: s("only"),
                    tables: vec!["orders".into(), "users".into()],
                    exclude_data: vec!["logs".into()],
                    ..SourceNode::default()
                },
                schedule: ScheduleNode {
                    kind: "cron".into(),
                    expression: s("15 3 * * *"),
                    ..ScheduleNode::default()
                },
                retention: RetentionNode {
                    keep_last: s("7"),
                    keep_within_days: s("30"),
                    max_total_bytes: s("1000000000"),
                    min_keep: s("1"),
                    gfs: Some(GfsNode {
                        daily: s("7"),
                        weekly: s("4"),
                        monthly: s("6"),
                        yearly: s("1"),
                    }),
                },
                options: OptionsNode {
                    compression: s("zstd"),
                    level: s("6"),
                    retries: s("3"),
                    connect_timeout_s: s("10"),
                    run_timeout_s: s("7200"),
                },
                targets: vec![
                    TargetNode {
                        destination: "d1".into(),
                        role: "primary".into(),
                        retention: None,
                    },
                    TargetNode {
                        destination: "d2".into(),
                        role: "copy".into(),
                        retention: Some(RetentionNode {
                            keep_last: s("3"),
                            min_keep: s("1"),
                            gfs: Some(GfsNode {
                                daily: s("1"),
                                ..GfsNode::default()
                            }),
                            ..RetentionNode::default()
                        }),
                    },
                ],
                hook_before: Some(HookNode {
                    program: "/usr/local/bin/maintenance".into(),
                    args: vec!["on".into(), " {plan} & <now> ".into()],
                    timeout_s: s("90"),
                    on_failure: s("abortRun"),
                }),
                hook_after: Some(HookNode {
                    program: "true".into(),
                    ..HookNode::default()
                }),
                conditions: Some(ConditionsNode {
                    ac_power_only: s("true"),
                    avoid_metered: s("false"),
                    ssids: vec!["Oficina".into(), "Casa \"5G\"".into()],
                    wake_for_copies: None,
                }),
            },
            TaskNode {
                id: "t2".into(),
                server: "s1".into(),
                name: "www".into(),
                enabled: s("false"),
                misfire: s("skip"),
                folder: None,
                source: SourceNode {
                    kind: "files".into(),
                    access: "local".into(),
                    root: s("/var/www"),
                    include: vec!["**/*.php".into()],
                    exclude: vec!["cache/**".into()],
                    follow_symlinks: s("false"),
                    preserve_metadata: s("true"),
                    volume: Some(SourceVolumeNode {
                        uuid: "5A1B-22CD".into(),
                        root: s("Fotos"),
                        label: s("FOTOS"),
                    }),
                    ..SourceNode::default()
                },
                schedule: ScheduleNode {
                    kind: "manual".into(),
                    when_connected_min_secs: s("43200"),
                    ..ScheduleNode::default()
                },
                retention: RetentionNode {
                    min_keep: s("2"),
                    ..RetentionNode::default()
                },
                options: OptionsNode::default(),
                ..TaskNode::default()
            },
        ],
        destinations: vec![
            DestinationNode {
                id: "d0".into(),
                name: "Este Mac".into(),
                kind: "thisMac".into(),
                enabled: s("true"),
                ..DestinationNode::default()
            },
            DestinationNode {
                id: "d1".into(),
                name: "NAS".into(),
                kind: "sftp".into(),
                enabled: s("true"),
                remote: Some(RemoteNode {
                    host: "nas.example.com".into(),
                    root: "/backups".into(),
                    access: AccessNode {
                        kind: "sftp".into(),
                        port: s("2222"),
                        user: s("arka"),
                        auth: s("password"),
                        secrets: vec![SecretNode {
                            name: "password".into(),
                            value: s("bmFz"),
                        }],
                        ..AccessNode::default()
                    },
                }),
                bandwidth: Some(BandwidthNode {
                    upload: s("500000"),
                    ..BandwidthNode::default()
                }),
                ..DestinationNode::default()
            },
            DestinationNode {
                id: "d2".into(),
                name: "Pendrive".into(),
                kind: "usbStick".into(),
                enabled: s("false"),
                volume: Some(VolumeNode {
                    uuid: "1234-ABCD".into(),
                    root: s("Arka"),
                    share: None,
                }),
                encryption: Some(EncryptionNode {
                    recipient: "age1abc".into(),
                    key: "k1".into(),
                    previous: vec![("k0".into(), "age1old".into())],
                }),
                quota: Some(QuotaNode {
                    max_bytes: "500000000000".into(),
                    when_full: s("stopAndWarn"),
                    warn_at_percent: s("80"),
                }),
                ..DestinationNode::default()
            },
            DestinationNode {
                id: "d3".into(),
                name: "R2".into(),
                kind: "s3Compatible".into(),
                s3: Some(S3Node {
                    provider: "cloudflareR2".into(),
                    endpoint: s("https://acc.r2.cloudflarestorage.com"),
                    region: "auto".into(),
                    bucket: "arka".into(),
                    prefix: s("copias"),
                    path_style: s("false"),
                    access_key: "AKIA".into(),
                    secret: Some(SecretNode {
                        name: "secret-key".into(),
                        value: None,
                    }),
                }),
                ..DestinationNode::default()
            },
            DestinationNode {
                id: "d4".into(),
                name: "Nextcloud".into(),
                kind: "webDav".into(),
                webdav: Some(WebDavNode {
                    url: "https://cloud.example.com/dav".into(),
                    root: None,
                    user: "ana".into(),
                    secret: Some(SecretNode {
                        name: "password".into(),
                        value: s("ZGF2"),
                    }),
                }),
                ..DestinationNode::default()
            },
        ],
        settings: Some(SettingsNode {
            max_concurrent_runs: s("4"),
            max_runs_per_server: s("1"),
            default_min_keep: s("1"),
            run_log_retention_days: s("90"),
            server_limits: vec![("s1".into(), "2".into())],
            notifications: Some(NotificationsNode {
                run_failed: s("true"),
                restore_failed: s("true"),
                low_space: s("true"),
                host_key_changed: s("true"),
                verification_failed: s("true"),
                run_succeeded: s("false"),
                webhook: Some(SecretNode {
                    name: "url".into(),
                    value: s("d2ViaG9vaw=="),
                }),
            }),
            verification: Some(VerificationNode {
                enabled: s("true"),
                every_days: s("7"),
                window_start_hour: s("1"),
                window_end_hour: s("6"),
            }),
            conditions: Some(ConditionsNode {
                avoid_metered: s("true"),
                wake_for_copies: s("true"),
                ..ConditionsNode::default()
            }),
        }),
        images: vec![ImageNode {
            sha256: "abc".into(),
            mime: "image/png".into(),
            bytes: vec![0x89, b'P', b'N', b'G', 0, 1, 2, 255],
        }],
    }
}

#[test]
fn every_element_survives_a_roundtrip() {
    let codec = XmlConfigCodec;
    let doc = document();
    let xml = codec.encode(&doc).unwrap();
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert!(xml.contains(&format!("xmlns=\"{CONFIG_NAMESPACE}\"")));
    assert!(xml.contains("Producción &amp; &lt;clientes&gt; &quot;VIP&quot;"));
    assert_eq!(codec.decode(&xml).unwrap(), doc);
    // Stable: the same document gives the same file.
    assert_eq!(codec.encode(&codec.decode(&xml).unwrap()).unwrap(), xml);
}

fn rejected(xml: &str) -> ConfigFormatError {
    XmlConfigCodec.decode(xml).unwrap_err()
}

fn header(body: &str) -> String {
    format!("<?xml version=\"1.0\"?>{body}")
}

#[test]
fn dtds_and_entities_are_refused() {
    // XXE: an external entity.
    let xxe = header(&format!(
        "<!DOCTYPE arka-config [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]>\
         <arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><groups>\
         <group id=\"g\" name=\"&xxe;\"/></groups></arka-config>"
    ));
    assert!(matches!(rejected(&xxe), ConfigFormatError::Malformed(m) if m.contains("DTD")));
    // "Billion laughs".
    let laughs = header(&format!(
        "<!DOCTYPE lolz [<!ENTITY lol \"lol\"><!ENTITY lol2 \"&lol;&lol;&lol;&lol;\">]>\
         <arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><tag>&lol2;</tag></arka-config>"
    ));
    assert!(matches!(rejected(&laughs), ConfigFormatError::Malformed(_)));
    // An entity without a DTD, in a text and in an attribute.
    let undefined = header(&format!(
        "<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><servers><server id=\"s\" \
         name=\"x\" host=\"h\"><tags><tag>&secret;</tag></tags></server></servers></arka-config>"
    ));
    assert!(
        matches!(rejected(&undefined), ConfigFormatError::Malformed(m) if m.contains("entity"))
    );
    let in_attribute = header(&format!(
        "<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><groups><group id=\"g\" \
         name=\"&secret;\"/></groups></arka-config>"
    ));
    assert!(matches!(
        rejected(&in_attribute),
        ConfigFormatError::Malformed(_)
    ));
    // The predefined ones and character references are fine.
    let ok = header(&format!(
        "<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><groups><group id=\"g\" \
         name=\"A &amp; B &#233;\"/></groups></arka-config>"
    ));
    assert_eq!(
        XmlConfigCodec.decode(&ok).unwrap().groups[0].name,
        "A & B é"
    );
}

#[test]
fn size_version_root_and_namespace_are_checked() {
    let big = format!(
        "<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><!--{}--></arka-config>",
        "x".repeat(MAX_CONFIG_BYTES)
    );
    assert!(matches!(rejected(&big), ConfigFormatError::TooLarge { .. }));
    let future = format!("<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"2\"/>");
    assert_eq!(
        rejected(&future),
        ConfigFormatError::UnsupportedVersion("2".into())
    );
    let garbage = format!("<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"uno\"/>");
    assert!(matches!(
        rejected(&garbage),
        ConfigFormatError::Malformed(_)
    ));
    assert!(matches!(
        rejected("<config version=\"1\"/>"),
        ConfigFormatError::Malformed(_)
    ));
    assert!(matches!(
        rejected("<arka-config xmlns=\"https://example.com/other\" version=\"1\"/>"),
        ConfigFormatError::Malformed(m) if m.contains("namespace")
    ));
    assert!(matches!(
        rejected("not xml at all"),
        ConfigFormatError::Malformed(_)
    ));
    assert!(matches!(
        rejected(&format!(
            "<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"><groups>"
        )),
        ConfigFormatError::Malformed(_)
    ));
    let deep = format!(
        "<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\">{}{}</arka-config>",
        "<a>".repeat(100),
        "</a>".repeat(100)
    );
    assert!(matches!(rejected(&deep), ConfigFormatError::Malformed(m) if m.contains("nested")));
    // An empty file of the current version is valid.
    let empty = format!("<arka-config xmlns=\"{CONFIG_NAMESPACE}\" version=\"1\"/>");
    assert_eq!(XmlConfigCodec.decode(&empty).unwrap().version, 1);
}

#[tokio::test]
async fn secrets_are_sealed_with_the_password() {
    let cipher = AgeConfigCipher::with_work_factor(10);
    let password = SecretString::from("correct horse battery".to_owned());
    let (seal, key) = cipher.create(&password).await.unwrap();
    let sealed = seal.seal(&SecretString::from("s3cr3t".to_owned())).unwrap();
    assert!(!sealed.contains("s3cr3t"));
    let opened = cipher.open(&key, &password).await.unwrap();
    assert_eq!(opened.open(&sealed).unwrap().expose_secret(), "s3cr3t");
    let wrong = SecretString::from("wrong".to_owned());
    assert_eq!(
        cipher.open(&key, &wrong).await.err(),
        Some(CipherError::WrongPassword)
    );
    // A secret of another file does not open with this key.
    let (other, _) = cipher.create(&password).await.unwrap();
    assert_eq!(other.open(&sealed).err(), Some(CipherError::WrongPassword));
    assert!(matches!(
        opened.open("not base64!"),
        Err(CipherError::Malformed(_))
    ));
}
