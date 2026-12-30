//! Streaming filter of a plain `pg_dump` by table, for restores of some tables only.
//!
//! A plain dump is a list of entries, each announced by a header comment
//! (`-- Name: orders; Type: TABLE; Schema: public; Owner: -`, or `-- Data for Name: …` for the
//! rows). With a selection of tables:
//!
//! - The header (`SET …`, `\restrict`) always runs; the `DROP … IF EXISTS` block of `--clean`
//!   is left out: Arka drops each selected table itself (`DROP TABLE … CASCADE`) right before
//!   creating it again (only when replacing).
//! - An entry runs when it belongs to a selected table: the table and its rows, defaults,
//!   constraints, triggers, policies, rules and comments (owner = first word of the name),
//!   its indexes (`ON <table>`), its sequences (`OWNED BY`, identity columns, `<table>_…`).
//! - Foreign keys of a selected table run when the referenced table is selected or exists in
//!   the target; otherwise they are skipped with a warning. When replacing, the foreign keys
//!   of other existing tables that point to a selected one (dropped by the `CASCADE`) and the
//!   existing views that use a selected table are created again.
//! - Other objects (schemas, extensions, types, functions…) run in a new database and are
//!   kept as they are when replacing. Privileges never run (the dumps have none).
//! - `\connect` never runs: a dump never leaves the database it is restored into.

use std::collections::HashSet;

use super::{display_name, quote_ident, split_table};

/// A header comment of a plain dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocHeader {
    pub name: String,
    /// `TABLE`, `TABLE DATA`, `INDEX`, `FK CONSTRAINT`…
    pub kind: String,
    /// `-` for objects without a schema.
    pub schema: String,
    /// `-- Data for Name:` (rows).
    pub data: bool,
}

/// Parses `-- Name: x; Type: T; Schema: s; Owner: o` (or `-- Data for Name: …`).
#[must_use]
pub fn parse_toc_header(line: &str) -> Option<TocHeader> {
    let line = line.trim_end_matches(['\r', '\n']);
    let (rest, data) = if let Some(r) = line.strip_prefix("-- Name: ") {
        (r, false)
    } else {
        (line.strip_prefix("-- Data for Name: ")?, true)
    };
    let (name, rest) = rest.rsplit_once("; Type: ")?;
    let (kind, rest) = rest.split_once("; Schema: ")?;
    let schema = rest.split_once("; Owner: ").map_or(rest, |(s, _)| s);
    Some(TocHeader {
        name: name.to_owned(),
        kind: kind.to_owned(),
        schema: schema.to_owned(),
        data,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Keep,
    Drop,
    /// Decided when the entry ends (its statement says which table it belongs to).
    Pending,
}

struct Entry {
    header: TocHeader,
    fate: Fate,
    body: Vec<u8>,
}

/// Where the text of the dump is, as `psql` reads it: a backslash command only exists outside
/// the literals, the quoted identifiers and the comments.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Lexer {
    #[default]
    Normal,
    /// `'…'`; `true` for `E'…'`, where a backslash escapes the next character.
    Quote(bool),
    /// `"…"`
    Ident,
    /// `$tag$ … $tag$`: the whole delimiter.
    Dollar(Vec<u8>),
    /// `/* … */`, which nest.
    Comment(u32),
}

const fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// The `$tag$` that starts at `at`, if there is one.
fn dollar_tag(line: &[u8], at: usize) -> Option<&[u8]> {
    let rest = line.get(at + 1..)?;
    let len = rest.iter().position(|&b| !is_word(b))?;
    let valid = rest[len] == b'$' && !rest[..len].first().is_some_and(u8::is_ascii_digit);
    valid.then(|| &line[at..=at + 1 + len])
}

impl Lexer {
    /// Reads a line from here; stops at the first backslash outside everything (the start of
    /// a `psql` command) and returns where it is.
    fn read(&mut self, line: &[u8]) -> Option<usize> {
        let mut i = 0;
        while i < line.len() {
            let (b, next) = (line[i], line.get(i + 1).copied());
            match self {
                Self::Normal => match b {
                    b'\\' => return Some(i),
                    b'-' if next == Some(b'-') => return None,
                    b'/' if next == Some(b'*') => {
                        *self = Self::Comment(1);
                        i += 1;
                    }
                    b'\'' => {
                        let escapes = i > 0
                            && matches!(line[i - 1], b'e' | b'E')
                            && (i < 2 || !is_word(line[i - 2]));
                        *self = Self::Quote(escapes);
                    }
                    b'"' => *self = Self::Ident,
                    b'$' if i == 0 || !is_word(line[i - 1]) => {
                        if let Some(tag) = dollar_tag(line, i) {
                            let tag = tag.to_vec();
                            i += tag.len() - 1;
                            *self = Self::Dollar(tag);
                        }
                    }
                    _ => {}
                },
                // A doubled quote closes and opens again: the same state.
                Self::Quote(true) if b == b'\\' => i += 1,
                Self::Quote(_) if b == b'\'' => {
                    if next == Some(b'\'') {
                        i += 1;
                    } else {
                        *self = Self::Normal;
                    }
                }
                Self::Ident if b == b'"' => *self = Self::Normal,
                Self::Dollar(tag) if line[i..].starts_with(tag) => {
                    i += tag.len() - 1;
                    *self = Self::Normal;
                }
                Self::Comment(depth) if b == b'*' && next == Some(b'/') => {
                    i += 1;
                    *depth -= 1;
                    if *depth == 0 {
                        *self = Self::Normal;
                    }
                }
                Self::Comment(depth) if b == b'/' && next == Some(b'*') => {
                    i += 1;
                    *depth += 1;
                }
                _ => {}
            }
            i += 1;
        }
        None
    }
}

/// The filter (see the module docs). Without a selection every line passes, except
/// `\connect`.
pub struct TocFilter {
    selected: Option<HashSet<(String, String)>>,
    replace: bool,
    existing: HashSet<(String, String)>,
    /// Settings the target server knows (`None` = do not check).
    settings: Option<HashSet<String>>,
    /// Schemas created by the dump (or by the filter) so far.
    schemas: HashSet<String>,
    entry: Option<Entry>,
    partial: Vec<u8>,
    lexer: Lexer,
    in_copy: bool,
    /// Tables (and views) whose entries ran, in dump order.
    pub tables: Vec<String>,
    pub warnings: Vec<String>,
    /// Statements and `COPY` blocks sent.
    pub statements: u64,
}

/// One identifier at the start of `s` (quoted or bare) and the rest.
fn ident(s: &str) -> Option<(String, &str)> {
    if let Some(rest) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '"' {
                if chars.peek().map(|(_, n)| *n) == Some('"') {
                    out.push('"');
                    chars.next();
                } else {
                    return Some((out, rest.get(i + 1..)?));
                }
            } else {
                out.push(c);
            }
        }
        None
    } else {
        let end = s
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(s.len());
        (end > 0).then(|| {
            (
                s.get(..end).unwrap_or_default().to_owned(),
                s.get(end..).unwrap_or_default(),
            )
        })
    }
}

/// `schema.table` right after `keyword` (an `ONLY` in between is skipped).
fn qualified_after(body: &str, keyword: &str) -> Option<(String, String)> {
    let start = body.find(keyword)? + keyword.len();
    let mut rest = body.get(start..)?.trim_start();
    if let Some(r) = rest.strip_prefix("ONLY ") {
        rest = r.trim_start();
    }
    let (first, rest) = ident(rest)?;
    match rest.strip_prefix('.') {
        Some(rest) => {
            let (second, _) = ident(rest)?;
            Some((first, second))
        }
        None => Some(("public".to_owned(), first)),
    }
}

/// The textual forms pg_dump may use for `schema.table`.
fn forms(schema: &str, table: &str) -> Vec<String> {
    let (qs, qt) = (quote_ident(schema), quote_ident(table));
    vec![
        format!("{schema}.{table}"),
        format!("{qs}.{table}"),
        format!("{schema}.{qt}"),
        format!("{qs}.{qt}"),
    ]
}

fn mentions(body: &str, schema: &str, table: &str) -> bool {
    forms(schema, table).iter().any(|form| {
        body.match_indices(form.as_str()).any(|(i, m)| {
            let before = body.get(..i).and_then(|b| b.chars().next_back());
            let after = body.get(i + m.len()..).and_then(|a| a.chars().next());
            let boundary = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            boundary(before) && boundary(after)
        })
    })
}

/// The first word of an entry name (`orders orders_pkey` → `orders`).
fn owner_of(name: &str) -> &str {
    name.split(' ').next().unwrap_or(name)
}

fn is_clean_drop(line: &str) -> bool {
    let l = line.trim_start();
    l.starts_with("DROP ") || (l.starts_with("ALTER ") && l.contains(" DROP "))
}

impl TocFilter {
    /// `tables`: the selection (`orders`, `sales.orders`); `None` = everything. `existing`:
    /// `(schema, name)` of the relations of the target before the restore.
    #[must_use]
    pub fn new(tables: Option<&[String]>, replace: bool, existing: Vec<(String, String)>) -> Self {
        Self {
            selected: tables.map(|t| t.iter().map(|n| split_table(n)).collect()),
            replace,
            existing: existing.into_iter().collect(),
            settings: None,
            schemas: ["public".to_owned()].into(),
            entry: None,
            partial: Vec::new(),
            lexer: Lexer::Normal,
            in_copy: false,
            tables: Vec::new(),
            warnings: Vec::new(),
            statements: 0,
        }
    }

    /// The settings of the target: a `SET` of an unknown one (a dump of a newer `pg_dump`,
    /// such as `transaction_timeout` before PostgreSQL 17) is left out.
    #[must_use]
    pub fn with_known_settings(mut self, settings: impl IntoIterator<Item = String>) -> Self {
        self.settings = Some(settings.into_iter().collect());
        self
    }

    fn unknown_setting(&self, line: &str) -> bool {
        let Some(known) = &self.settings else {
            return false;
        };
        line.strip_prefix("SET ")
            .and_then(|rest| rest.split([' ', '=']).next())
            .is_some_and(|name| !name.is_empty() && !name.contains('.') && !known.contains(name))
    }

    fn is_selected(&self, schema: &str, table: &str) -> bool {
        self.selected
            .as_ref()
            .is_none_or(|s| s.contains(&(schema.to_owned(), table.to_owned())))
    }

    fn selected_tables(&self) -> Vec<(String, String)> {
        self.selected.iter().flatten().cloned().collect()
    }

    /// Feeds a chunk of the dump; the lines to run are appended to `out`.
    pub fn push(&mut self, chunk: &[u8], out: &mut Vec<u8>) {
        let mut rest = chunk;
        while let Some(pos) = rest.iter().position(|&b| b == b'\n') {
            let (line, tail) = rest.split_at(pos + 1);
            if self.partial.is_empty() {
                self.line(line, out);
            } else {
                let mut full = std::mem::take(&mut self.partial);
                full.extend_from_slice(line);
                self.line(&full, out);
            }
            rest = tail;
        }
        self.partial.extend_from_slice(rest);
    }

    /// End of the dump: the last line and the last entry.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        if !self.partial.is_empty() {
            let mut last = std::mem::take(&mut self.partial);
            last.push(b'\n');
            self.line(&last, out);
        }
        self.close_entry(out);
    }

    fn emit(&mut self, line: &[u8], out: &mut Vec<u8>) {
        if !self.in_copy && line.trim_ascii_end().ends_with(b";") {
            self.statements += 1;
        }
        out.extend_from_slice(line);
    }

    fn line(&mut self, line: &[u8], out: &mut Vec<u8>) {
        let trimmed = line.trim_ascii_end();
        if self.in_copy {
            if trimmed == b"\\." {
                self.in_copy = false;
            }
            self.route(line, out);
            return;
        }
        // Inside a literal or a comment that started before, nothing of this line is a
        // header, a `COPY` or a command: a function body may look like any of them.
        let inside = self.lexer != Lexer::Normal;
        let command = self.lexer.read(line);
        if inside || command.is_some_and(|at| !line[..at].trim_ascii().is_empty()) {
            match command {
                None => self.route(line, out),
                Some(at) => {
                    self.meta_command(&line[at..]);
                    let mut kept = line[..at].to_vec();
                    kept.push(b'\n');
                    self.route(&kept, out);
                }
            }
            return;
        }
        let trimmed = trimmed.trim_ascii_start();
        if trimmed.starts_with(b"-- Name: ") || trimmed.starts_with(b"-- Data for Name: ") {
            let text = String::from_utf8_lossy(trimmed);
            if let Some(header) = parse_toc_header(&text) {
                self.close_entry(out);
                self.open_entry(header, out);
                self.route(line, out);
                return;
            }
        }
        if trimmed.starts_with(b"\\connect") {
            self.warnings
                .push("Se omitió un \\connect del volcado".to_owned());
            return;
        }
        if trimmed.starts_with(b"\\") {
            // Only what `pg_dump` itself writes (`\restrict`/`\unrestrict`); `\!`, `\o`,
            // `\copy … from program` or `\i` would run local shell commands from a dump.
            if trimmed.starts_with(b"\\restrict") || trimmed.starts_with(b"\\unrestrict") {
                self.close_entry(out);
                self.emit(line, out);
            } else {
                self.meta_command(trimmed);
            }
            return;
        }
        // Off, a backslash would escape a quote in a plain literal and hide a command from us:
        // `pg_dump` always turns it on.
        let lower = trimmed.to_ascii_lowercase();
        if lower
            .windows(27)
            .any(|w| w == b"standard_conforming_strings")
            && trimmed != b"SET standard_conforming_strings = on;"
        {
            self.warnings
                .push("Se omitió un cambio de standard_conforming_strings del volcado".to_owned());
            return;
        }
        if trimmed.starts_with(b"COPY ") && trimmed.ends_with(b"FROM stdin;") {
            self.route(line, out);
            self.in_copy = true;
            return;
        }
        if self.entry.is_none() {
            // Header of the dump: settings always, the `--clean` drops only without a filter.
            let text = String::from_utf8_lossy(trimmed);
            if self.selected.is_some() && is_clean_drop(&text) {
                return;
            }
            if self.unknown_setting(&text) {
                self.warnings.push(format!(
                    "Se omitió un ajuste que este servidor no conoce: {text}"
                ));
                return;
            }
            self.emit(line, out);
            return;
        }
        self.route(line, out);
    }

    fn route(&mut self, line: &[u8], out: &mut Vec<u8>) {
        match self.entry.as_mut().map(|e| e.fate) {
            None | Some(Fate::Keep) => {
                let in_copy = self.in_copy;
                if !in_copy && line.trim_ascii_end().ends_with(b";") {
                    self.statements += 1;
                }
                out.extend_from_slice(line);
            }
            Some(Fate::Drop) => {}
            Some(Fate::Pending) => {
                if let Some(e) = self.entry.as_mut() {
                    e.body.extend_from_slice(line);
                }
            }
        }
    }

    fn meta_command(&mut self, command: &[u8]) {
        self.warnings.push(format!(
            "Se omitió un meta-comando de psql del volcado: {}",
            String::from_utf8_lossy(command.trim_ascii_end())
        ));
    }

    fn record_table(&mut self, name: String) {
        if !self.tables.contains(&name) {
            self.tables.push(name);
        }
    }

    fn open_entry(&mut self, header: TocHeader, out: &mut Vec<u8>) {
        let schema = header.schema.clone();
        let kind = header.kind.as_str();
        if kind == "SCHEMA" {
            self.schemas.insert(header.name.clone());
        } else if matches!(kind, "TABLE" | "VIEW" | "SEQUENCE" | "MATERIALIZED VIEW")
            && schema != "-"
            && !self.schemas.contains(&schema)
            && self.is_selected(&schema, &header.name)
        {
            // `pg_dump -t` leaves the schema of a table out.
            let create = format!("CREATE SCHEMA IF NOT EXISTS {};\n", quote_ident(&schema));
            self.emit(create.as_bytes(), out);
            self.schemas.insert(schema.clone());
        }
        let fate = if self.selected.is_none() {
            if kind == "TABLE" && !header.data {
                self.record_table(display_name(&schema, &header.name));
            }
            Fate::Keep
        } else {
            match kind {
                "TABLE" | "TABLE DATA" | "TABLE ATTACH" => {
                    if self.is_selected(&schema, &header.name) {
                        if kind == "TABLE" && !header.data {
                            if self.replace {
                                let drop = format!(
                                    "DROP TABLE IF EXISTS {}.{} CASCADE;\n",
                                    quote_ident(&schema),
                                    quote_ident(&header.name)
                                );
                                self.emit(drop.as_bytes(), out);
                            }
                            self.record_table(display_name(&schema, &header.name));
                        }
                        Fate::Keep
                    } else {
                        Fate::Drop
                    }
                }
                "VIEW" | "MATERIALIZED VIEW" | "MATERIALIZED VIEW DATA" => {
                    if self.is_selected(&schema, &header.name) {
                        if self.replace && kind != "MATERIALIZED VIEW DATA" {
                            self.emit(self.drop_view(kind, &schema, &header.name).as_bytes(), out);
                        }
                        if kind != "MATERIALIZED VIEW DATA" {
                            self.record_table(display_name(&schema, &header.name));
                        }
                        Fate::Keep
                    } else if self.replace
                        && self
                            .existing
                            .contains(&(schema.clone(), header.name.clone()))
                    {
                        Fate::Pending
                    } else {
                        Fate::Drop
                    }
                }
                "DEFAULT" | "CONSTRAINT" | "CHECK CONSTRAINT" | "TRIGGER" | "POLICY" | "RULE"
                | "ROW SECURITY" => {
                    if self.is_selected(&schema, owner_of(&header.name)) {
                        Fate::Keep
                    } else {
                        Fate::Drop
                    }
                }
                "FK CONSTRAINT" | "INDEX" | "SEQUENCE" | "SEQUENCE OWNED BY" | "SEQUENCE SET" => {
                    Fate::Pending
                }
                "COMMENT" => {
                    let target = header
                        .name
                        .strip_prefix("TABLE ")
                        .or_else(|| header.name.strip_prefix("VIEW "))
                        .or_else(|| {
                            header
                                .name
                                .strip_prefix("COLUMN ")
                                .and_then(|c| c.split('.').next())
                        })
                        .or_else(|| header.name.split(" ON ").nth(1));
                    match target {
                        Some(t) if self.is_selected(&schema, t) => Fate::Keep,
                        Some(_) => Fate::Drop,
                        None if self.replace => Fate::Drop,
                        None => Fate::Keep,
                    }
                }
                "ACL" | "DEFAULT ACL" => Fate::Drop,
                _ if self.replace => Fate::Drop,
                _ => Fate::Keep,
            }
        };
        self.entry = Some(Entry {
            header,
            fate,
            body: Vec::new(),
        });
    }

    fn drop_view(&self, kind: &str, schema: &str, name: &str) -> String {
        let what = if kind == "VIEW" {
            "VIEW"
        } else {
            "MATERIALIZED VIEW"
        };
        format!(
            "DROP {what} IF EXISTS {}.{} CASCADE;\n",
            quote_ident(schema),
            quote_ident(name)
        )
    }

    fn close_entry(&mut self, out: &mut Vec<u8>) {
        let Some(entry) = self.entry.take() else {
            return;
        };
        if entry.fate != Fate::Pending {
            return;
        }
        let body = String::from_utf8_lossy(&entry.body).into_owned();
        let h = &entry.header;
        let selected = self.selected_tables();
        let keep = match h.kind.as_str() {
            "INDEX" => {
                qualified_after(&body, " ON ").is_some_and(|(s, t)| self.is_selected(&s, &t))
            }
            "FK CONSTRAINT" => {
                let owner = (h.schema.clone(), owner_of(&h.name).to_owned());
                let referenced = qualified_after(&body, "REFERENCES ");
                let owner_selected = self.is_selected(&owner.0, &owner.1);
                match referenced {
                    Some(r) => {
                        let ref_selected = self.is_selected(&r.0, &r.1);
                        if owner_selected && (ref_selected || self.existing.contains(&r)) {
                            true
                        } else if owner_selected {
                            self.warnings.push(format!(
                                "Se omitió la clave foránea {}: apunta a {}, que no se restaura",
                                h.name,
                                display_name(&r.0, &r.1)
                            ));
                            false
                        } else {
                            self.replace && ref_selected && self.existing.contains(&owner)
                        }
                    }
                    None => owner_selected,
                }
            }
            "SEQUENCE" | "SEQUENCE OWNED BY" | "SEQUENCE SET" => selected.iter().any(|(s, t)| {
                mentions(&body, s, t) || (*s == h.schema && h.name.starts_with(&format!("{t}_")))
            }),
            "VIEW" | "MATERIALIZED VIEW" | "MATERIALIZED VIEW DATA" => {
                let uses = selected.iter().any(|(s, t)| mentions(&body, s, t));
                if uses && h.kind != "MATERIALIZED VIEW DATA" {
                    self.emit(self.drop_view(&h.kind, &h.schema, &h.name).as_bytes(), out);
                }
                uses
            }
            _ => false,
        };
        if keep {
            for line in entry.body.split_inclusive(|&b| b == b'\n') {
                if line.trim_ascii_end().ends_with(b";") {
                    self.statements += 1;
                }
                out.extend_from_slice(line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"--
-- PostgreSQL database dump
--

\restrict abc123

SET statement_timeout = 0;
SELECT pg_catalog.set_config('search_path', '', false);
ALTER TABLE IF EXISTS ONLY public.invoices DROP CONSTRAINT IF EXISTS invoices_order_fk;
DROP INDEX IF EXISTS public.orders_customer_idx;
DROP TABLE IF EXISTS public.orders;
DROP SEQUENCE IF EXISTS public.orders_id_seq;
\connect other

--
-- Name: mood; Type: TYPE; Schema: public; Owner: -
--

CREATE TYPE public.mood AS ENUM ('ok');

--
-- Name: orders; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.orders (
    id integer NOT NULL,
    customer_id integer
);

--
-- Name: orders_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.orders_id_seq AS integer;

--
-- Name: orders_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.orders_id_seq OWNED BY public.orders.id;

--
-- Name: customers; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.customers (id integer NOT NULL);

--
-- Name: invoices; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.invoices (id integer, order_id integer);

--
-- Name: order_totals; Type: VIEW; Schema: public; Owner: -
--

CREATE VIEW public.order_totals AS
 SELECT count(*) AS n
   FROM public.orders;

--
-- Name: orders id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.orders ALTER COLUMN id SET DEFAULT nextval('public.orders_id_seq'::regclass);

--
-- Data for Name: orders; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.orders (id, customer_id) FROM stdin;
1	1
-- Name: fake; Type: TABLE; Schema: public; Owner: -
\.

--
-- Data for Name: customers; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.customers (id) FROM stdin;
1
\.

--
-- Name: orders_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.orders_id_seq', 1, true);

--
-- Name: orders orders_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.orders
    ADD CONSTRAINT orders_pkey PRIMARY KEY (id);

--
-- Name: orders_customer_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX orders_customer_idx ON public.orders USING btree (customer_id);

--
-- Name: orders orders_customer_fk; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.orders
    ADD CONSTRAINT orders_customer_fk FOREIGN KEY (customer_id) REFERENCES public.customers(id);

--
-- Name: invoices invoices_order_fk; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invoices
    ADD CONSTRAINT invoices_order_fk FOREIGN KEY (order_id) REFERENCES public.orders(id);

--
-- PostgreSQL database dump complete
--

\unrestrict abc123
"#;

    fn run(f: &mut TocFilter) -> String {
        let mut out = Vec::new();
        for chunk in DUMP.as_bytes().chunks(13) {
            f.push(chunk, &mut out);
        }
        f.finish(&mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn shell_meta_commands_are_dropped() {
        let mut f = TocFilter::new(None, false, vec![]);
        let mut out = Vec::new();
        f.push(b"\\! touch /tmp/pwned\nselect 1;\n", &mut out);
        f.finish(&mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("touch"), "{text}");
        assert!(text.contains("select 1;"));
        assert!(f.warnings.iter().any(|w| w.contains("meta-comando")));
    }

    fn filtered(dump: &str) -> (String, usize) {
        let mut f = TocFilter::new(None, false, vec![]);
        let mut out = Vec::new();
        for chunk in dump.as_bytes().chunks(7) {
            f.push(chunk, &mut out);
        }
        f.finish(&mut out);
        (String::from_utf8(out).unwrap(), f.warnings.len())
    }

    #[test]
    fn a_meta_command_is_dropped_wherever_psql_would_run_it() {
        for dump in [
            "  \\! touch pwned\n",
            "select 1 \\! touch pwned\n",
            "select 'a''b', E'it\\'s', $$x$$ \\! touch pwned\n",
            "/* a\n*/ \\! touch pwned\n",
            "select 'a\nb' \\g |touch pwned\n",
        ] {
            let (text, warnings) = filtered(dump);
            assert!(!text.contains("touch"), "{dump:?} -> {text:?}");
            assert_eq!(warnings, 1, "{dump:?}");
        }
        let (text, _) = filtered("SET standard_conforming_strings = off;\nselect 1;\n");
        assert_eq!(text, "select 1;\n");
    }

    #[test]
    fn a_backslash_inside_a_literal_or_a_comment_is_data() {
        for dump in [
            "CREATE FUNCTION f() RETURNS text AS $_$\n\\d is text\n-- Name: x; Type: TABLE; Schema: public; Owner: -\nCOPY a FROM stdin;\n$_$ LANGUAGE sql;\n",
            "COMMENT ON TABLE a IS 'one\n\\! two\nthree';\n",
            "SELECT E'a\\\\', \"we\\ird\";\n",
            "-- C:\\path\nselect $1;\n",
            "SET standard_conforming_strings = on;\n",
            "COPY public.a (b) FROM stdin;\n\\N\n\\\\! x'\n\\.\nselect 1;\n",
        ] {
            assert_eq!(filtered(dump), (dump.to_owned(), 0));
        }
    }

    #[test]
    fn headers_are_parsed() {
        let h = parse_toc_header(
            "-- Name: orders orders_pkey; Type: CONSTRAINT; Schema: public; Owner: -",
        )
        .unwrap();
        assert_eq!(h.name, "orders orders_pkey");
        assert_eq!(h.kind, "CONSTRAINT");
        assert_eq!(h.schema, "public");
        assert!(!h.data);
        let d = parse_toc_header("-- Data for Name: logs; Type: TABLE DATA; Schema: app; Owner: -")
            .unwrap();
        assert!(d.data);
        assert_eq!(d.schema, "app");
        assert!(parse_toc_header("-- PostgreSQL database dump").is_none());
    }

    #[test]
    fn identifiers_after_keywords() {
        assert_eq!(
            qualified_after(
                "CREATE INDEX i ON ONLY public.\"We\"\"ird\" USING btree",
                " ON "
            ),
            Some(("public".into(), "We\"ird".into()))
        );
        assert_eq!(
            qualified_after("REFERENCES sales.orders(id);", "REFERENCES "),
            Some(("sales".into(), "orders".into()))
        );
        assert!(mentions("FROM public.orders;", "public", "orders"));
        assert!(!mentions("FROM public.orders_archive;", "public", "orders"));
    }

    #[test]
    fn without_a_selection_everything_but_connect_runs() {
        let mut f = TocFilter::new(None, false, vec![]);
        let out = run(&mut f);
        assert_eq!(out, DUMP.replace("\\connect other\n", ""));
        assert_eq!(f.tables, vec!["orders", "customers", "invoices"]);
        assert_eq!(f.warnings.len(), 1);
        assert!(f.statements > 10);
    }

    #[test]
    fn settings_the_target_does_not_know_are_left_out() {
        let mut f = TocFilter::new(None, false, vec![])
            .with_known_settings(["statement_timeout".to_owned()]);
        let mut out = Vec::new();
        f.push(
            b"SET statement_timeout = 0;\nSET transaction_timeout = 0;\n",
            &mut out,
        );
        f.finish(&mut out);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "SET statement_timeout = 0;\n"
        );
        assert_eq!(f.warnings.len(), 1);
    }

    #[test]
    fn a_new_database_with_some_tables() {
        let mut f = TocFilter::new(Some(&["orders".to_owned()]), false, vec![]);
        let out = run(&mut f);
        assert!(out.contains("\\restrict abc123") && out.contains("\\unrestrict abc123"));
        assert!(out.contains("SET statement_timeout"));
        assert!(
            !out.contains("DROP TABLE IF EXISTS public.orders;"),
            "{out}"
        );
        assert!(out.contains("CREATE TYPE public.mood"));
        assert!(out.contains("CREATE TABLE public.orders"));
        assert!(out.contains("CREATE SEQUENCE public.orders_id_seq"));
        assert!(out.contains("OWNED BY public.orders.id"));
        assert!(out.contains("setval('public.orders_id_seq'"));
        assert!(out.contains("COPY public.orders"));
        assert!(
            out.contains("-- Name: fake"),
            "COPY rows are data, not headers"
        );
        assert!(out.contains("orders_pkey") && out.contains("orders_customer_idx"));
        assert!(!out.contains("CREATE TABLE public.customers"));
        assert!(!out.contains("COPY public.customers"));
        assert!(!out.contains("CREATE VIEW"));
        // customers is not restored nor in the new database: its key is skipped.
        assert!(!out.contains("orders_customer_fk FOREIGN KEY"));
        assert!(!out.contains("invoices_order_fk FOREIGN KEY"));
        assert_eq!(f.tables, vec!["orders"]);
        assert!(f.warnings.iter().any(|w| w.contains("orders_customer_fk")));
    }

    #[test]
    fn replacing_some_tables_drops_and_rebuilds_their_dependants() {
        let existing = ["orders", "customers", "invoices", "order_totals"]
            .iter()
            .map(|t| ("public".to_owned(), (*t).to_owned()))
            .collect();
        let mut f = TocFilter::new(Some(&["orders".to_owned()]), true, existing);
        let out = run(&mut f);
        let drop = out
            .find("DROP TABLE IF EXISTS \"public\".\"orders\" CASCADE;")
            .unwrap();
        let create = out.find("CREATE TABLE public.orders").unwrap();
        assert!(drop < create);
        assert!(!out.contains("CREATE TYPE public.mood"), "kept as it is");
        assert!(
            out.contains("orders_customer_fk FOREIGN KEY"),
            "customers exists"
        );
        assert!(
            out.contains("invoices_order_fk FOREIGN KEY"),
            "dropped by the cascade"
        );
        assert!(out.contains("DROP VIEW IF EXISTS \"public\".\"order_totals\" CASCADE;"));
        assert!(out.contains("CREATE VIEW public.order_totals"));
        assert!(!out.contains("CREATE TABLE public.invoices"));
        assert!(f.warnings.iter().all(|w| !w.contains("orders_customer_fk")));
    }
}
