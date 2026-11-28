#![allow(clippy::unwrap_used)]

use arka_application::ops::config::{
    AccessNode, AppearanceNode, CONFIG_NAMESPACE, ConfigDocument, GfsNode, GroupNode, ImageNode,
    MAX_CONFIG_BYTES, NotificationsNode, OptionsNode, RetentionNode, ScheduleNode, SecretNode,
    ServerNode, SettingsNode, SourceNode, TaskNode, TunnelNode, VerificationNode,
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
                    every_secs: None,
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
                    ..SourceNode::default()
                },
                schedule: ScheduleNode {
                    kind: "interval".into(),
                    expression: None,
                    every_secs: s("3600"),
                },
                retention: RetentionNode {
                    min_keep: s("2"),
                    ..RetentionNode::default()
                },
                options: OptionsNode::default(),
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
