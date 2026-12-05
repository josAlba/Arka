//! Writes a [`ConfigDocument`] as XML (version 1, SDD §9.5). Hand-written (the layout is
//! fixed and small): every text and attribute is escaped, the output is indented and stable.

use std::fmt::Write as _;

use arka_application::ops::config::{
    AccessNode, AppearanceNode, BandwidthNode, CONFIG_NAMESPACE, ConditionsNode, ConfigDocument,
    DestinationNode, HookNode, RetentionNode, SEAL_SCHEME, SecretNode, SettingsNode, TaskNode,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// Escapes text and attribute values (`&`, `<`, `>`, quotes and control characters).
fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' | '\r' | '\t' => {
                let _ = write!(out, "&#{};", u32::from(c));
            }
            // Not representable in XML 1.0: dropped (the domain refuses them anyway).
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

struct Out {
    xml: String,
    depth: usize,
}

type Attrs<'a> = [(&'a str, Option<&'a str>)];

impl Out {
    fn indent(&mut self) {
        for _ in 0..self.depth {
            self.xml.push_str("  ");
        }
    }

    fn tag(&mut self, name: &str, attrs: &Attrs<'_>) {
        self.indent();
        self.xml.push('<');
        self.xml.push_str(name);
        for (key, value) in attrs {
            if let Some(value) = value {
                let _ = write!(self.xml, " {key}=\"{}\"", escape(value));
            }
        }
    }

    fn open(&mut self, name: &str, attrs: &Attrs<'_>) {
        self.tag(name, attrs);
        self.xml.push_str(">\n");
        self.depth += 1;
    }

    fn close(&mut self, name: &str) {
        self.depth = self.depth.saturating_sub(1);
        self.indent();
        let _ = writeln!(self.xml, "</{name}>");
    }

    fn empty(&mut self, name: &str, attrs: &Attrs<'_>) {
        self.tag(name, attrs);
        self.xml.push_str("/>\n");
    }

    fn text(&mut self, name: &str, attrs: &Attrs<'_>, text: &str) {
        self.tag(name, attrs);
        let _ = writeln!(self.xml, ">{}</{name}>", escape(text));
    }

    fn list(&mut self, wrapper: &str, item: &str, values: &[String]) {
        if values.is_empty() {
            return;
        }
        self.open(wrapper, &[]);
        for value in values {
            self.text(item, &[], value);
        }
        self.close(wrapper);
    }

    fn appearance(&mut self, appearance: Option<&AppearanceNode>) {
        if let Some(a) = appearance {
            self.empty(
                "appearance",
                &[("color", a.color.as_deref()), ("icon", a.icon.as_deref())],
            );
        }
    }

    fn bandwidth(&mut self, bandwidth: Option<&BandwidthNode>) {
        let Some(b) = bandwidth else { return };
        let attrs = [
            ("upload", b.upload.as_deref()),
            ("download", b.download.as_deref()),
            ("apply-to-databases", b.apply_to_databases.as_deref()),
        ];
        if b.windows.is_empty() {
            self.empty("bandwidth", &attrs);
            return;
        }
        self.open("bandwidth", &attrs);
        for w in &b.windows {
            self.empty(
                "window",
                &[
                    ("days", Some(&w.days)),
                    ("from", Some(&w.from)),
                    ("to", Some(&w.to)),
                    ("upload", w.upload.as_deref()),
                    ("download", w.download.as_deref()),
                ],
            );
        }
        self.close("bandwidth");
    }

    fn secret(&mut self, secret: &SecretNode) {
        match &secret.value {
            Some(value) => self.text(
                "secret",
                &[("ref", Some(&secret.name)), ("encrypted", Some("age"))],
                value,
            ),
            None => self.empty("secret", &[("ref", Some(&secret.name))]),
        }
    }

    fn retention(&mut self, r: &RetentionNode) {
        let attrs = [
            ("keep-last", r.keep_last.as_deref()),
            ("keep-within-days", r.keep_within_days.as_deref()),
            ("max-total-bytes", r.max_total_bytes.as_deref()),
            ("min-keep", r.min_keep.as_deref()),
        ];
        match &r.gfs {
            Some(g) => {
                self.open("retention", &attrs);
                self.empty(
                    "gfs",
                    &[
                        ("daily", g.daily.as_deref()),
                        ("weekly", g.weekly.as_deref()),
                        ("monthly", g.monthly.as_deref()),
                        ("yearly", g.yearly.as_deref()),
                    ],
                );
                self.close("retention");
            }
            None => self.empty("retention", &attrs),
        }
    }

    fn hook(&mut self, name: &str, h: &HookNode) {
        let attrs = [
            ("program", Some(h.program.as_str())),
            ("timeout-s", h.timeout_s.as_deref()),
            ("on-failure", h.on_failure.as_deref()),
        ];
        if h.args.is_empty() {
            self.empty(name, &attrs);
        } else {
            self.open(name, &attrs);
            for arg in &h.args {
                self.text("arg", &[], arg);
            }
            self.close(name);
        }
    }

    fn conditions(&mut self, c: &ConditionsNode) {
        let attrs = [
            ("ac-power-only", c.ac_power_only.as_deref()),
            ("avoid-metered", c.avoid_metered.as_deref()),
            ("wake-for-copies", c.wake_for_copies.as_deref()),
        ];
        if c.ssids.is_empty() {
            self.empty("conditions", &attrs);
        } else {
            self.open("conditions", &attrs);
            for ssid in &c.ssids {
                self.text("ssid", &[], ssid);
            }
            self.close("conditions");
        }
    }

    fn destination(&mut self, d: &DestinationNode) {
        self.open(
            "destination",
            &[
                ("id", Some(&d.id)),
                ("name", Some(&d.name)),
                ("kind", Some(&d.kind)),
                ("enabled", d.enabled.as_deref()),
            ],
        );
        if let Some(v) = &d.volume {
            self.empty(
                "volume",
                &[
                    ("uuid", Some(&v.uuid)),
                    ("root", v.root.as_deref()),
                    ("share", v.share.as_deref()),
                ],
            );
        }
        if let Some(r) = &d.remote {
            self.open(
                "remote",
                &[("host", Some(&r.host)), ("root", Some(&r.root))],
            );
            self.access(&r.access);
            self.close("remote");
        }
        if let Some(s) = &d.s3 {
            let attrs = [
                ("provider", Some(s.provider.as_str())),
                ("endpoint", s.endpoint.as_deref()),
                ("region", Some(s.region.as_str())),
                ("bucket", Some(s.bucket.as_str())),
                ("prefix", s.prefix.as_deref()),
                ("path-style", s.path_style.as_deref()),
                ("access-key", Some(s.access_key.as_str())),
            ];
            match &s.secret {
                Some(secret) => {
                    self.open("s3", &attrs);
                    self.secret(secret);
                    self.close("s3");
                }
                None => self.empty("s3", &attrs),
            }
        }
        if let Some(w) = &d.webdav {
            let attrs = [
                ("url", Some(w.url.as_str())),
                ("root", w.root.as_deref()),
                ("user", Some(w.user.as_str())),
            ];
            match &w.secret {
                Some(secret) => {
                    self.open("webdav", &attrs);
                    self.secret(secret);
                    self.close("webdav");
                }
                None => self.empty("webdav", &attrs),
            }
        }
        if let Some(e) = &d.encryption {
            let attrs = [
                ("recipient", Some(e.recipient.as_str())),
                ("key", Some(e.key.as_str())),
            ];
            if e.previous.is_empty() {
                self.empty("encryption", &attrs);
            } else {
                self.open("encryption", &attrs);
                for (key, recipient) in &e.previous {
                    self.empty(
                        "previous",
                        &[("key", Some(key)), ("recipient", Some(recipient))],
                    );
                }
                self.close("encryption");
            }
        }
        if let Some(q) = &d.quota {
            self.empty(
                "quota",
                &[
                    ("max-bytes", Some(&q.max_bytes)),
                    ("when-full", q.when_full.as_deref()),
                    ("warn-at-percent", q.warn_at_percent.as_deref()),
                ],
            );
        }
        self.bandwidth(d.bandwidth.as_ref());
        self.close("destination");
    }

    fn access(&mut self, a: &AccessNode) {
        let attrs: Vec<(&str, Option<&str>)> = vec![
            ("kind", Some(a.kind.as_str())),
            ("port", a.port.as_deref()),
            ("user", a.user.as_deref()),
            ("tls", a.tls.as_deref()),
            ("security", a.security.as_deref()),
            ("transport", a.transport.as_deref()),
            ("auth", a.auth.as_deref()),
            ("key-path", a.key_path.as_deref()),
            ("host-key", a.host_key.as_deref()),
            ("certificate", a.certificate.as_deref()),
            ("socket", a.socket.as_deref()),
            ("monitoring", a.monitoring.as_deref()),
            ("auth-source", a.auth_source.as_deref()),
            ("folder", a.folder.as_deref()),
            ("credentials", a.credentials.as_deref()),
            ("volume-uuid", a.volume_uuid.as_deref()),
            ("volume-root", a.volume_root.as_deref()),
            ("volume-label", a.volume_label.as_deref()),
        ];
        let (tunnel_secrets, own): (Vec<&SecretNode>, Vec<&SecretNode>) = a
            .secrets
            .iter()
            .partition(|s| s.name.starts_with("tunnel-") || s.name.starts_with("jump-"));
        if a.tunnel.is_none() && own.is_empty() {
            self.empty("access", &attrs);
            return;
        }
        self.open("access", &attrs);
        for secret in own {
            self.secret(secret);
        }
        if let Some(t) = &a.tunnel {
            let attrs = [
                ("via", t.via.as_deref()),
                ("credentials", t.credentials.as_deref()),
                ("db-host", t.db_host.as_deref()),
                ("host", t.host.as_deref()),
                ("port", t.port.as_deref()),
                ("user", t.user.as_deref()),
                ("auth", t.auth.as_deref()),
                ("key-path", t.key_path.as_deref()),
                ("host-key", t.host_key.as_deref()),
            ];
            if tunnel_secrets.is_empty() {
                self.empty("tunnel", &attrs);
            } else {
                self.open("tunnel", &attrs);
                for secret in tunnel_secrets {
                    self.secret(secret);
                }
                self.close("tunnel");
            }
        }
        self.close("access");
    }

    fn task(&mut self, t: &TaskNode) {
        self.open(
            "task",
            &[
                ("id", Some(&t.id)),
                ("server", Some(&t.server)),
                ("name", Some(&t.name)),
                ("enabled", t.enabled.as_deref()),
                ("misfire", t.misfire.as_deref()),
                ("folder", t.folder.as_deref()),
            ],
        );
        let s = &t.source;
        let attrs = [
            ("kind", Some(s.kind.as_str())),
            ("access", Some(s.access.as_str())),
            ("database", s.database.as_deref()),
            ("root", s.root.as_deref()),
            ("follow-symlinks", s.follow_symlinks.as_deref()),
            ("preserve-metadata", s.preserve_metadata.as_deref()),
            ("respect-arkaignore", s.respect_arkaignore.as_deref()),
            ("respect-gitignore", s.respect_gitignore.as_deref()),
            ("file", s.file.as_deref()),
            ("docker-volume", s.docker_volume.as_deref()),
            ("pause-containers", s.pause_containers.as_deref()),
        ];
        let has_children = s.tables_mode.is_some()
            || !s.exclude_data.is_empty()
            || !s.include.is_empty()
            || !s.exclude.is_empty()
            || s.volume.is_some();
        if has_children {
            self.open("source", &attrs);
            if let Some(mode) = &s.tables_mode {
                if s.tables.is_empty() {
                    self.empty("tables", &[("mode", Some(mode))]);
                } else {
                    self.open("tables", &[("mode", Some(mode))]);
                    for table in &s.tables {
                        self.text("table", &[], table);
                    }
                    self.close("tables");
                }
            }
            self.list("exclude-data", "table", &s.exclude_data);
            self.list("include", "glob", &s.include);
            self.list("exclude", "glob", &s.exclude);
            if let Some(v) = &s.volume {
                self.empty(
                    "volume",
                    &[
                        ("uuid", Some(&v.uuid)),
                        ("root", v.root.as_deref()),
                        ("label", v.label.as_deref()),
                    ],
                );
            }
            self.close("source");
        } else {
            self.empty("source", &attrs);
        }
        let sc = &t.schedule;
        let attrs = [
            ("kind", Some(sc.kind.as_str())),
            ("expression", sc.expression.as_deref()),
            ("every-secs", sc.every_secs.as_deref()),
        ];
        match &sc.when_connected_min_secs {
            Some(secs) => {
                self.open("schedule", &attrs);
                self.empty("when-connected", &[("min-interval-secs", Some(secs))]);
                self.close("schedule");
            }
            None => self.empty("schedule", &attrs),
        }
        self.retention(&t.retention);
        let o = &t.options;
        self.empty(
            "options",
            &[
                ("compression", o.compression.as_deref()),
                ("level", o.level.as_deref()),
                ("retries", o.retries.as_deref()),
                ("connect-timeout-s", o.connect_timeout_s.as_deref()),
                ("run-timeout-s", o.run_timeout_s.as_deref()),
            ],
        );
        if !t.targets.is_empty() {
            self.open("targets", &[]);
            for target in &t.targets {
                let attrs = [
                    ("destination", Some(target.destination.as_str())),
                    ("role", Some(target.role.as_str())),
                ];
                match &target.retention {
                    Some(r) => {
                        self.open("target", &attrs);
                        self.retention(r);
                        self.close("target");
                    }
                    None => self.empty("target", &attrs),
                }
            }
            self.close("targets");
        }
        if t.hook_before.is_some() || t.hook_after.is_some() {
            self.open("hooks", &[]);
            if let Some(h) = &t.hook_before {
                self.hook("before", h);
            }
            if let Some(h) = &t.hook_after {
                self.hook("after", h);
            }
            self.close("hooks");
        }
        if let Some(c) = &t.conditions {
            self.conditions(c);
        }
        self.close("task");
    }

    fn settings(&mut self, s: &SettingsNode) {
        self.open(
            "settings",
            &[
                ("max-concurrent-runs", s.max_concurrent_runs.as_deref()),
                ("max-runs-per-server", s.max_runs_per_server.as_deref()),
                ("default-min-keep", s.default_min_keep.as_deref()),
                (
                    "run-log-retention-days",
                    s.run_log_retention_days.as_deref(),
                ),
            ],
        );
        for (server, limit) in &s.server_limits {
            self.empty(
                "server-limit",
                &[("server", Some(server)), ("limit", Some(limit))],
            );
        }
        if let Some(n) = &s.notifications {
            let attrs = [
                ("run-failed", n.run_failed.as_deref()),
                ("restore-failed", n.restore_failed.as_deref()),
                ("low-space", n.low_space.as_deref()),
                ("host-key-changed", n.host_key_changed.as_deref()),
                ("verification-failed", n.verification_failed.as_deref()),
                ("run-succeeded", n.run_succeeded.as_deref()),
            ];
            match &n.webhook {
                Some(webhook) => {
                    self.open("notifications", &attrs);
                    self.open("webhook", &[]);
                    self.secret(webhook);
                    self.close("webhook");
                    self.close("notifications");
                }
                None => self.empty("notifications", &attrs),
            }
        }
        if let Some(v) = &s.verification {
            self.empty(
                "verification",
                &[
                    ("enabled", v.enabled.as_deref()),
                    ("every-days", v.every_days.as_deref()),
                    ("window-start-hour", v.window_start_hour.as_deref()),
                    ("window-end-hour", v.window_end_hour.as_deref()),
                ],
            );
        }
        if let Some(c) = &s.conditions {
            self.conditions(c);
        }
        self.close("settings");
    }
}

/// The XML of `doc`.
pub(crate) fn write(doc: &ConfigDocument) -> String {
    let mut out = Out {
        xml: String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"),
        depth: 0,
    };
    let version = doc.version.to_string();
    out.open(
        "arka-config",
        &[
            ("xmlns", Some(CONFIG_NAMESPACE)),
            ("version", Some(&version)),
            ("exported-at", doc.exported_at.as_deref()),
            ("app-version", doc.app_version.as_deref()),
        ],
    );
    if let Some(key) = &doc.sealed_key {
        out.empty(
            "encryption",
            &[("scheme", Some(SEAL_SCHEME)), ("key", Some(key))],
        );
    }
    out.open("groups", &[]);
    for g in &doc.groups {
        let position = g.position.as_deref();
        let attrs = [
            ("id", Some(g.id.as_str())),
            ("name", Some(g.name.as_str())),
            ("position", position),
        ];
        if g.appearance.is_some() {
            out.open("group", &attrs);
            out.appearance(g.appearance.as_ref());
            out.close("group");
        } else {
            out.empty("group", &attrs);
        }
    }
    out.close("groups");
    out.open("servers", &[]);
    for s in &doc.servers {
        out.open(
            "server",
            &[
                ("id", Some(&s.id)),
                ("name", Some(&s.name)),
                ("host", Some(&s.host)),
                ("group", s.group.as_deref()),
            ],
        );
        out.appearance(s.appearance.as_ref());
        out.list("tags", "tag", &s.tags);
        for access in &s.accesses {
            out.access(access);
        }
        out.bandwidth(s.bandwidth.as_ref());
        out.close("server");
    }
    out.close("servers");
    if !doc.destinations.is_empty() {
        out.open("destinations", &[]);
        for destination in &doc.destinations {
            out.destination(destination);
        }
        out.close("destinations");
    }
    out.open("tasks", &[]);
    for task in &doc.tasks {
        out.task(task);
    }
    out.close("tasks");
    if let Some(settings) = &doc.settings {
        out.settings(settings);
    }
    if !doc.images.is_empty() {
        out.open("images", &[]);
        for image in &doc.images {
            out.text(
                "image",
                &[("sha256", Some(&image.sha256)), ("mime", Some(&image.mime))],
                &STANDARD.encode(&image.bytes),
            );
        }
        out.close("images");
    }
    out.close("arka-config");
    out.xml
}
