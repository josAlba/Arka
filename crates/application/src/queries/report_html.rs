//! The exported report of a version: one self-contained HTML file (inline CSS, no scripts,
//! no external resources) with the palette of the app, light and dark (`prefers-color-scheme`)
//! and a print style.

use std::fmt::Write as _;

use chrono::{DateTime, Utc};

use crate::dto::{SourceKindDto, VersionReportDto, VersionStatusDto, timestamp};
use crate::format;
use crate::ports::{IndexFile, IndexFileKind, IndexFileStatus};
use arka_domain::shared::ByteSize;

const STYLE: &str = r#"
:root{color-scheme:dark;--bg-0:#0a0d12;--bg-1:#10141b;--bg-2:#161b24;--fg-1:#e8ebf0;--fg-2:#a0a8b8;--fg-3:#687083;--ok:#34d399;--warn:#fbbf24;--err:#f87171;--info:#60a5fa;--border:color-mix(in oklab,var(--fg-1) 10%,transparent);--tint-ok:color-mix(in oklab,var(--ok) 12%,transparent);--tint-warn:color-mix(in oklab,var(--warn) 12%,transparent);--tint-err:color-mix(in oklab,var(--err) 12%,transparent)}
@media (prefers-color-scheme:light){:root{color-scheme:light;--bg-0:#f5f6f8;--bg-1:#fff;--bg-2:#fff;--fg-1:#0e1218;--fg-2:#485062;--fg-3:#7a8394;--ok:#0e9f6e;--warn:#b7791f;--err:#d92d3f;--info:#2563eb}}
*{box-sizing:border-box}body{margin:0;background:var(--bg-0);color:var(--fg-1);font:14px/1.5 "Inter Variable",Inter,-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;-webkit-font-smoothing:antialiased}
main{max-width:1080px;margin:0 auto;padding:40px 32px 64px}
header{display:flex;gap:20px;align-items:flex-start;justify-content:space-between;margin-bottom:28px}
h1{font-size:26px;font-weight:650;letter-spacing:-.01em;margin:0 0 4px}h2{font-size:15px;font-weight:600;margin:32px 0 12px;color:var(--fg-1)}
.sub{color:var(--fg-2)}.mono{font-family:"JetBrains Mono Variable","JetBrains Mono",ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12.5px}
.badge{display:inline-flex;gap:6px;align-items:center;padding:3px 10px;border-radius:999px;font-size:12px;font-weight:600;border:1px solid var(--border)}
.badge.ok{color:var(--ok);background:var(--tint-ok)}.badge.warn{color:var(--warn);background:var(--tint-warn)}.badge.err{color:var(--err);background:var(--tint-err)}
.cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(200px,1fr));gap:12px}
.card{background:var(--bg-1);border:1px solid var(--border);border-radius:14px;padding:14px 16px}
.card .k{color:var(--fg-3);font-size:11.5px;text-transform:uppercase;letter-spacing:.06em}.card .v{font-size:18px;font-weight:600;margin-top:2px;word-break:break-word}
table{width:100%;border-collapse:collapse;background:var(--bg-1);border:1px solid var(--border);border-radius:14px;overflow:hidden}
th,td{text-align:left;padding:8px 12px;border-bottom:1px solid var(--border);vertical-align:top}th{color:var(--fg-3);font-weight:600;font-size:11.5px;text-transform:uppercase;letter-spacing:.05em;background:var(--bg-2)}
tr:last-child td{border-bottom:0}td.n{text-align:right;font-variant-numeric:tabular-nums}
.bar{height:6px;border-radius:3px;background:var(--ok);opacity:.8}
.lvl-warn{color:var(--warn)}.lvl-error{color:var(--err)}.st-vanished,.st-unreadable{color:var(--err)}.st-changed,.st-skipped{color:var(--warn)}
dl{display:grid;grid-template-columns:max-content 1fr;gap:6px 18px;margin:0}dt{color:var(--fg-3)}dd{margin:0;word-break:break-all}
footer{margin-top:48px;color:var(--fg-3);font-size:12px}
@media print{body{background:#fff;color:#000}main{padding:0}.card,table{break-inside:avoid}}
"#;

fn esc(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

fn e(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    esc(&mut out, text);
    out
}

fn size(bytes: u64) -> String {
    format::bytes(ByteSize::new(bytes))
}

/// `850 ms`, `12 s`, `3 min 05 s`, `1 h 02 min`.
fn duration(ms: u64) -> String {
    let s = ms / 1000;
    if ms < 1000 {
        format!("{ms} ms")
    } else if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    }
}

fn opt(value: Option<&str>) -> String {
    value.map_or_else(|| "—".to_owned(), e)
}

fn date(raw: Option<&str>) -> String {
    raw.map_or_else(
        || "—".to_owned(),
        |r| {
            DateTime::parse_from_rfc3339(r).map_or_else(
                |_| e(r),
                |d| {
                    d.with_timezone(&Utc)
                        .format("%d/%m/%Y %H:%M:%S UTC")
                        .to_string()
                },
            )
        },
    )
}

fn mode_string(mode: Option<u32>) -> String {
    mode.map_or_else(
        || "—".to_owned(),
        |m| {
            let mut s = String::with_capacity(9);
            for (i, c) in ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x']
                .iter()
                .enumerate()
            {
                s.push(if m & (0o400 >> i) == 0 { '-' } else { *c });
            }
            format!("{s} ({:o})", m & 0o7777)
        },
    )
}

fn card(out: &mut String, key: &str, value: &str) {
    let _ = write!(
        out,
        r#"<div class="card"><div class="k">{}</div><div class="v">{value}</div></div>"#,
        e(key)
    );
}

fn status_label(status: IndexFileStatus) -> &'static str {
    match status {
        IndexFileStatus::Stored => "guardado",
        IndexFileStatus::Skipped => "omitido",
        IndexFileStatus::Vanished => "desaparecido",
        IndexFileStatus::Unreadable => "ilegible",
        IndexFileStatus::Changed => "cambió al copiarse",
    }
}

/// «1 240 ficheros (3,4 GB) y 2 carpetas excluidos por 3 ficheros de exclusión».
pub(crate) fn ignore_summary(ignore: &crate::dto::ReportIgnoreDto) -> String {
    let files = match ignore.ignored_files {
        1 => "1 fichero".to_owned(),
        n => format!("{n} ficheros"),
    };
    let dirs = match ignore.ignored_dirs {
        0 => String::new(),
        1 => " y 1 carpeta".to_owned(),
        n => format!(" y {n} carpetas"),
    };
    let by = match ignore.files.len() {
        1 => format!("1 fichero de exclusión ({})", ignore.files[0].path),
        n => format!("{n} ficheros de exclusión"),
    };
    format!(
        "{files} ({}){dirs} excluidos por {by}",
        crate::format::bytes(arka_domain::shared::ByteSize::new(ignore.ignored_bytes))
    )
}

/// Renders the report (`files`: the tree, already limited by the caller).
#[must_use]
#[allow(clippy::too_many_lines)]
pub(crate) fn render_report(
    report: &VersionReportDto,
    files: &[IndexFile],
    generated_at: DateTime<Utc>,
) -> String {
    let s = &report.summary;
    let mut o = String::with_capacity(32 * 1024 + files.len() * 256);
    o.push_str("<!DOCTYPE html>\n<html lang=\"es\"><head><meta charset=\"utf-8\">");
    o.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">");
    let _ = write!(
        o,
        "<title>Informe · {} · {}</title><style>{STYLE}</style></head><body><main>",
        e(&s.plan_name),
        e(&s.created_at)
    );
    // Header.
    let (badge, label) = match (s.status, s.warnings) {
        (VersionStatusDto::Available, 0) => ("ok", "Disponible".to_owned()),
        (VersionStatusDto::Available, n) => ("warn", format!("Disponible · {n} avisos")),
        (VersionStatusDto::Missing, _) => ("err", "No encontrada".to_owned()),
        (VersionStatusDto::Corrupt, _) => ("err", "Dañada".to_owned()),
        (VersionStatusDto::Deleted, _) => ("err", "Borrada".to_owned()),
    };
    let kind = match s.kind {
        SourceKindDto::Database => "Base de datos",
        SourceKindDto::Files => "Ficheros",
    };
    let _ = write!(
        o,
        r#"<header><div><div class="sub">Informe de la versión · Arka</div><h1>{}</h1><div class="sub">{} · {} · {}</div></div><span class="badge {badge}">{}</span></header>"#,
        e(&s.plan_name),
        e(&s.server_name),
        kind,
        date(Some(&s.created_at)),
        e(&label)
    );
    // Summary cards.
    o.push_str("<section class=\"cards\">");
    card(&mut o, "Contenido", &e(&s.contents));
    card(&mut o, "Tamaño original", &size(s.original_bytes));
    card(&mut o, "Tamaño guardado", &size(s.stored_bytes));
    card(&mut o, "Duración", &duration(s.duration_ms));
    card(&mut o, "Avisos", &s.warnings.to_string());
    card(&mut o, "Origen", &e(&s.trigger));
    o.push_str("</section>");

    o.push_str("<h2>Resumen</h2><table><tbody>");
    let rows: Vec<(&str, String)> = vec![
        (
            "Fichero",
            format!("<span class=\"mono\">{}</span>", e(&s.file)),
        ),
        (
            "SHA-256 del zip",
            format!("<span class=\"mono\">{}</span>", e(&s.sha256)),
        ),
        (
            "SHA-256 del contenido",
            format!(
                "<span class=\"mono\">{}</span>",
                opt(s.sha256_of_content.as_deref())
            ),
        ),
        ("Compresión", opt(s.compression.as_deref())),
        (
            "Cifrado",
            s.encryption
                .as_deref()
                .map_or_else(|| "Sin cifrar".to_owned(), e),
        ),
        ("Terminada", date(s.finished_at.as_deref())),
        ("Versión de Arka", opt(s.app_version.as_deref())),
        (
            "Ejecución",
            format!("<span class=\"mono\">{}</span>", e(&s.run_id)),
        ),
    ];
    for (k, v) in rows {
        let _ = write!(o, "<tr><th>{k}</th><td>{v}</td></tr>");
    }
    o.push_str("</tbody></table>");

    if !report.has_index {
        o.push_str("<h2>Índice</h2><p class=\"sub\">Esta versión es anterior al índice: solo se conoce el resumen del registro.</p>");
    }
    if let (Some(host), Some(server)) = (&report.host, &report.server) {
        o.push_str("<h2>Equipo y servidor</h2><section class=\"cards\">");
        card(
            &mut o,
            "Equipo",
            &format!(
                "{}<div class=\"sub\">{} {}{}</div>",
                e(&host.name),
                e(&host.os),
                opt(host.os_version.as_deref()),
                host.model
                    .as_deref()
                    .map(|m| format!(" · {}", e(m)))
                    .unwrap_or_default()
            ),
        );
        card(
            &mut o,
            "Servidor",
            &format!(
                "{}<div class=\"sub\">{} · {}{}</div>",
                e(&server.name),
                e(&server.host),
                e(&server.access_kind),
                server
                    .server_version
                    .as_deref()
                    .map(|v| format!(" · {}", e(v)))
                    .unwrap_or_default()
            ),
        );
        if let Some(group) = &server.group_name {
            card(&mut o, "Grupo", &e(group));
        }
        o.push_str("</section>");
    }
    if !report.phases.is_empty() {
        o.push_str("<h2>Fases</h2><table><thead><tr><th>Fase</th><th>Intento</th><th>Inicio</th><th class=\"n\">Duración</th><th class=\"n\">Bytes</th><th class=\"n\">Elementos</th><th>Resultado</th></tr></thead><tbody>");
        for p in &report.phases {
            let _ = write!(
                o,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
                e(&p.phase),
                p.attempt,
                date(Some(&p.started_at)),
                duration(p.duration_ms),
                size(p.bytes),
                format::integer(p.items),
                opt(p.outcome.as_deref())
            );
        }
        o.push_str("</tbody></table>");
    }
    if !report.tables.is_empty() {
        let max = report
            .tables
            .iter()
            .filter_map(|t| t.dump_bytes)
            .max()
            .unwrap_or(1)
            .max(1);
        o.push_str("<h2>Tablas</h2><table><thead><tr><th>Tabla</th><th>Motor</th><th class=\"n\">Filas</th><th class=\"n\">Datos</th><th class=\"n\">Índices</th><th class=\"n\">Volcado</th><th>Huella</th></tr></thead><tbody>");
        for t in &report.tables {
            let width = t.dump_bytes.unwrap_or(0).saturating_mul(100) / max;
            let _ = write!(
                o,
                "<tr><td>{}{}<div class=\"bar\" style=\"width:{width}%\"></div></td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"mono\">{}</td></tr>",
                e(&t.name),
                if t.kind == "view" {
                    " <span class=\"sub\">(vista)</span>"
                } else {
                    ""
                },
                opt(t.engine.as_deref()),
                t.rows.map_or_else(|| "—".to_owned(), format::integer),
                t.data_bytes.map_or_else(|| "—".to_owned(), size),
                t.index_bytes.map_or_else(|| "—".to_owned(), size),
                t.dump_bytes.map_or_else(|| "—".to_owned(), size),
                t.dump_sha256
                    .as_deref()
                    .map_or_else(|| "—".to_owned(), |h| e(h.get(..16).unwrap_or(h)))
            );
        }
        o.push_str("</tbody></table>");
    }
    if !report.objects.is_empty() {
        o.push_str("<h2>Vistas, rutinas, triggers y eventos</h2><table><thead><tr><th>Tipo</th><th>Nombre</th><th>Definer</th><th>Huella</th></tr></thead><tbody>");
        for obj in &report.objects {
            let _ = write!(
                o,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"mono\">{}</td></tr>",
                e(&obj.kind),
                e(&obj.name),
                opt(obj.definer.as_deref()),
                obj.definition_sha256
                    .as_deref()
                    .map_or_else(|| "—".to_owned(), |h| e(h.get(..16).unwrap_or(h)))
            );
        }
        o.push_str("</tbody></table>");
    }
    if let Some(tree) = &report.tree {
        o.push_str("<h2>Ficheros</h2><section class=\"cards\">");
        card(&mut o, "Ficheros", &format::integer(tree.files));
        card(&mut o, "Carpetas", &format::integer(tree.directories));
        card(&mut o, "Enlaces", &format::integer(tree.symlinks));
        card(&mut o, "Tamaño", &size(tree.bytes));
        o.push_str("</section>");
        if !tree.by_type.is_empty() {
            let max = tree
                .by_type
                .iter()
                .map(|t| t.bytes)
                .max()
                .unwrap_or(1)
                .max(1);
            o.push_str("<h2>Por tipo</h2><table><thead><tr><th>Tipo</th><th class=\"n\">Ficheros</th><th class=\"n\">Tamaño</th></tr></thead><tbody>");
            for t in &tree.by_type {
                let width = t.bytes.saturating_mul(100) / max;
                let _ = write!(
                    o,
                    "<tr><td>{}<div class=\"bar\" style=\"width:{width}%\"></div></td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                    e(&t.label),
                    format::integer(t.items.unwrap_or(0)),
                    size(t.bytes)
                );
            }
            o.push_str("</tbody></table>");
        }
        if !tree.has_ctime || !tree.has_btime {
            o.push_str("<p class=\"sub\">El origen no da todas las fechas (por SFTP solo hay modificación y acceso): las que faltan aparecen como «—».</p>");
        }
    }
    if !files.is_empty() {
        o.push_str("<h2>Árbol</h2><table><thead><tr><th>Ruta</th><th class=\"n\">Tamaño</th><th>Permisos</th><th>Propietario</th><th>Modificado</th><th>Creado</th><th>Estado</th><th>SHA-256</th></tr></thead><tbody>");
        for f in files {
            let path = match f.kind {
                IndexFileKind::Dir => format!("{}/", e(&f.path)),
                IndexFileKind::Symlink => {
                    format!("{} → {}", e(&f.path), opt(f.symlink_target.as_deref()))
                }
                IndexFileKind::File => e(&f.path),
            };
            let owner = match (&f.owner, f.uid) {
                (Some(o), _) => e(o),
                (None, Some(uid)) => uid.to_string(),
                (None, None) => "—".to_owned(),
            };
            let _ = write!(
                o,
                "<tr><td class=\"mono\">{path}</td><td class=\"n\">{}</td><td class=\"mono\">{}</td><td>{owner}</td><td>{}</td><td>{}</td><td class=\"st-{}\">{}</td><td class=\"mono\">{}</td></tr>",
                if f.kind == IndexFileKind::File {
                    size(f.size)
                } else {
                    String::new()
                },
                mode_string(f.mode),
                date(f.mtime.map(timestamp).as_deref()),
                date(f.btime.map(timestamp).as_deref()),
                f.status.as_str(),
                status_label(f.status),
                f.sha256
                    .as_deref()
                    .map_or_else(|| "—".to_owned(), |h| e(h.get(..16).unwrap_or(h)))
            );
        }
        o.push_str("</tbody></table>");
    }
    if let Some(ignore) = &report.ignore {
        let _ = write!(
            o,
            "<h2>Exclusiones</h2><p class=\"sub\">{}</p>",
            e(&ignore_summary(ignore))
        );
        if !ignore.files.is_empty() {
            o.push_str("<table><thead><tr><th>Fichero</th><th class=\"n\">Reglas</th><th>SHA-256</th></tr></thead><tbody>");
            for f in &ignore.files {
                let _ = write!(
                    o,
                    "<tr><td class=\"mono\">{}</td><td class=\"n\">{}</td><td class=\"mono\">{}</td></tr>",
                    e(&f.path),
                    f.rules.len(),
                    opt(f.sha256.as_deref())
                );
            }
            o.push_str("</tbody></table>");
        }
    }
    if let Some(d) = &report.dedup {
        let size = |n: u64| e(&crate::format::bytes(arka_domain::shared::ByteSize::new(n)));
        o.push_str("<h2>Deduplicación</h2><table><tbody>");
        let rows = [
            ("Tamaño de la versión", size(d.logical_bytes)),
            ("Guardado nuevo", size(d.new_stored_bytes)),
            ("Reutilizado", size(d.reused_bytes)),
            ("Ficheros leídos", d.files_read.to_string()),
            ("Ficheros reutilizados", d.files_reused.to_string()),
            (
                "Fragmentos nuevos",
                format!("{} de {}", d.chunks_new, d.chunks_total),
            ),
            (
                "Época de la clave",
                format!("<span class=\"mono\">{}</span>", e(&d.key_id)),
            ),
        ];
        for (k, v) in rows {
            let _ = write!(o, "<tr><th>{k}</th><td>{v}</td></tr>");
        }
        o.push_str("</tbody></table>");
    }
    if !report.warnings.is_empty() {
        o.push_str("<h2>Avisos</h2><table><thead><tr><th>Hora</th><th>Código</th><th>Ruta</th><th>Mensaje</th></tr></thead><tbody>");
        for w in &report.warnings {
            let _ = write!(
                o,
                "<tr><td>{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td>{}</td></tr>",
                date(Some(&w.at)),
                e(&w.code),
                opt(w.path.as_deref()),
                e(&w.message)
            );
        }
        o.push_str("</tbody></table>");
    }
    if !report.log.is_empty() {
        o.push_str("<h2>Log</h2><table><tbody>");
        for l in &report.log {
            let _ = write!(
                o,
                "<tr><td class=\"mono\">{}</td><td class=\"lvl-{}\">{}</td><td>{}</td></tr>",
                date(Some(&l.at)),
                e(&l.level),
                e(&l.level),
                e(&l.message)
            );
        }
        o.push_str("</tbody></table>");
    }
    let _ = writeln!(
        o,
        "<footer>Generado por Arka el {} · índice formato {}</footer></main></body></html>",
        generated_at.format("%d/%m/%Y %H:%M UTC"),
        report
            .format_version
            .map_or_else(|| "—".to_owned(), |v| v.to_string())
    );
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_formats() {
        assert_eq!(
            e("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        assert_eq!(mode_string(Some(0o644)), "rw-r--r-- (644)");
        assert_eq!(mode_string(None), "—");
    }
}
