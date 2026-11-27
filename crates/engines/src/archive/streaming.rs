//! Puente async → sync para escribir un zip en *streaming* (ADR-008).
//!
//! El lado async envía entradas (nombre, metadatos y bloques de bytes) por un
//! canal acotado; el escritor corre en `spawn_blocking` con un [`ZipBuilder`].
//! El canal acotado aplica contrapresión: la descarga nunca adelanta al
//! compresor en más de `CHANNEL_CAPACITY` bloques.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::{ArchiveOptions, ArchiveSummary, EntryMeta, EntrySummary, ZipBuilder};
use crate::common::{EngineError, Result};

/// Mensajes en vuelo como máximo (bloques de hasta 256 KiB).
const CHANNEL_CAPACITY: usize = 16;

type Reply<T> = oneshot::Sender<Result<T>>;

enum Msg {
    Start {
        name: String,
        meta: EntryMeta,
    },
    Chunk(Bytes),
    End(Reply<EntrySummary>),
    Abort(Reply<()>),
    Sizes(Reply<Vec<(String, u64)>>),
    Bytes {
        name: String,
        data: Bytes,
        reply: Reply<EntrySummary>,
    },
    Directory {
        name: String,
        meta: EntryMeta,
        reply: Reply<EntrySummary>,
    },
    Symlink {
        name: String,
        target: String,
        meta: EntryMeta,
        reply: Reply<EntrySummary>,
    },
    Finish,
}

/// Extremo async del escritor de zip. Las entradas son secuenciales:
/// `start_entry` → `send_chunk`* → `end_entry` (o `abort_entry`).
///
/// Si se suelta sin llamar a [`finish`](Self::finish), el escritor aborta,
/// borra el fichero parcial y su `JoinHandle` devuelve `Cancelled`.
#[derive(Debug)]
pub struct ZipSender {
    tx: mpsc::Sender<Msg>,
    failure: Arc<Mutex<Option<EngineError>>>,
    entries: Vec<EntrySummary>,
    entry_open: bool,
}

/// Crea el zip en `path` y arranca el escritor en `spawn_blocking`.
/// Debe llamarse dentro de un runtime de tokio.
pub fn spawn_streaming_zip(
    path: &Path,
    opts: ArchiveOptions,
) -> (ZipSender, JoinHandle<Result<ArchiveSummary>>) {
    let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
    let failure = Arc::new(Mutex::new(None));
    let path = path.to_path_buf();
    let writer_failure = Arc::clone(&failure);
    let handle = tokio::task::spawn_blocking(move || run_writer(path, opts, rx, writer_failure));
    (
        ZipSender {
            tx,
            failure,
            entries: Vec::new(),
            entry_open: false,
        },
        handle,
    )
}

impl ZipSender {
    fn stored_failure(&self) -> Option<EngineError> {
        self.failure.lock().ok().and_then(|f| f.clone())
    }

    fn closed_error(&self) -> EngineError {
        self.stored_failure()
            .unwrap_or_else(|| EngineError::Internal("zip writer stopped".to_owned()))
    }

    async fn send(&self, msg: Msg) -> Result<()> {
        self.tx.send(msg).await.map_err(|_| self.closed_error())
    }

    async fn request<T>(&self, make: impl FnOnce(Reply<T>) -> Msg) -> Result<T> {
        let (reply, rx) = oneshot::channel();
        self.send(make(reply)).await?;
        rx.await.map_err(|_| self.closed_error())?
    }

    /// Entradas confirmadas por el escritor hasta ahora.
    pub fn entries(&self) -> &[EntrySummary] {
        &self.entries
    }

    pub async fn start_entry(&mut self, name: &str, meta: EntryMeta) -> Result<()> {
        if self.entry_open {
            return Err(EngineError::Internal(format!(
                "cannot start {name}: another entry is open"
            )));
        }
        super::validate_entry_name(name)?;
        if let Some(e) = self.stored_failure() {
            return Err(e);
        }
        self.send(Msg::Start {
            name: name.to_owned(),
            meta,
        })
        .await?;
        self.entry_open = true;
        Ok(())
    }

    /// Envía un bloque de la entrada abierta. Los errores de escritura se
    /// detectan aquí en cuanto el escritor falla, o como tarde en `end_entry`.
    pub async fn send_chunk(&mut self, chunk: Bytes) -> Result<()> {
        if !self.entry_open {
            return Err(EngineError::Internal("no open zip entry".to_owned()));
        }
        if let Some(e) = self.stored_failure() {
            return Err(e);
        }
        if chunk.is_empty() {
            return Ok(());
        }
        self.send(Msg::Chunk(chunk)).await
    }

    pub async fn end_entry(&mut self) -> Result<EntrySummary> {
        if !self.entry_open {
            return Err(EngineError::Internal("no open zip entry".to_owned()));
        }
        self.entry_open = false;
        let summary = self.request(Msg::End).await?;
        self.entries.push(summary.clone());
        Ok(summary)
    }

    /// Compressed size of every closed entry so far (see [`ZipBuilder::stored_sizes`]).
    pub async fn stored_sizes(&mut self) -> Result<Vec<(String, u64)>> {
        self.request(Msg::Sizes).await
    }

    /// Descarta la entrada abierta (no-op si no hay ninguna).
    pub async fn abort_entry(&mut self) -> Result<()> {
        if !self.entry_open {
            return Ok(());
        }
        self.entry_open = false;
        self.request(Msg::Abort).await
    }

    pub async fn add_bytes(&mut self, name: &str, data: Bytes) -> Result<EntrySummary> {
        let name = name.to_owned();
        let summary = self
            .request(|reply| Msg::Bytes { name, data, reply })
            .await?;
        self.entries.push(summary.clone());
        Ok(summary)
    }

    pub async fn add_directory(&mut self, name: &str, meta: EntryMeta) -> Result<EntrySummary> {
        let name = name.to_owned();
        let summary = self
            .request(|reply| Msg::Directory { name, meta, reply })
            .await?;
        self.entries.push(summary.clone());
        Ok(summary)
    }

    pub async fn add_symlink(
        &mut self,
        name: &str,
        target: &str,
        meta: EntryMeta,
    ) -> Result<EntrySummary> {
        let (name, target) = (name.to_owned(), target.to_owned());
        let summary = self
            .request(|reply| Msg::Symlink {
                name,
                target,
                meta,
                reply,
            })
            .await?;
        self.entries.push(summary.clone());
        Ok(summary)
    }

    /// Pide al escritor que cierre el zip. El resultado final se obtiene
    /// esperando el `JoinHandle` devuelto por [`spawn_streaming_zip`].
    pub async fn finish(mut self) -> Result<()> {
        if self.entry_open {
            self.abort_entry().await?;
        }
        self.send(Msg::Finish).await
    }
}

fn remove_partial(path: &PathBuf) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), "could not remove partial zip: {e}");
    }
}

fn run_writer(
    path: PathBuf,
    opts: ArchiveOptions,
    mut rx: mpsc::Receiver<Msg>,
    failure: Arc<Mutex<Option<EngineError>>>,
) -> Result<ArchiveSummary> {
    let fail = |e: EngineError| {
        if let Ok(mut f) = failure.lock()
            && f.is_none()
        {
            *f = Some(e.clone());
        }
        e
    };
    let mut builder = match ZipBuilder::create(&path, opts) {
        Ok(b) => b,
        Err(e) => return Err(fail(e)),
    };
    let mut failed: Option<EngineError> = None;

    while let Some(msg) = rx.blocking_recv() {
        // Tras un fallo se siguen consumiendo mensajes para responder con el
        // error (y no bloquear al lado async) hasta que se cierre el canal.
        if let Some(err) = &failed {
            match msg {
                Msg::Start { .. } | Msg::Chunk(_) => {}
                Msg::End(reply) | Msg::Bytes { reply, .. } => {
                    let _ = reply.send(Err(err.clone()));
                }
                Msg::Directory { reply, .. } | Msg::Symlink { reply, .. } => {
                    let _ = reply.send(Err(err.clone()));
                }
                Msg::Abort(reply) => {
                    let _ = reply.send(Err(err.clone()));
                }
                Msg::Sizes(reply) => {
                    let _ = reply.send(Err(err.clone()));
                }
                Msg::Finish => break,
            }
            continue;
        }
        match msg {
            Msg::Start { name, meta } => {
                if let Err(e) = builder.start_entry(&name, meta) {
                    failed = Some(fail(e));
                }
            }
            Msg::Chunk(data) => {
                if let Err(e) = builder.write_chunk(&data) {
                    failed = Some(fail(e));
                }
            }
            Msg::End(reply) => {
                let res = builder.end_entry();
                if let Err(e) = &res {
                    failed = Some(fail(e.clone()));
                }
                let _ = reply.send(res);
            }
            Msg::Abort(reply) => {
                let res = builder.abort_entry();
                if let Err(e) = &res {
                    failed = Some(fail(e.clone()));
                }
                let _ = reply.send(res);
            }
            Msg::Sizes(reply) => {
                let _ = reply.send(Ok(builder.stored_sizes()));
            }
            Msg::Bytes { name, data, reply } => {
                let res = builder.add_bytes(&name, &data);
                // Un nombre inválido o duplicado no rompe el zip.
                if let Err(e @ (EngineError::Io(_) | EngineError::DiskFull(_))) = &res {
                    failed = Some(fail(e.clone()));
                }
                let _ = reply.send(res);
            }
            Msg::Directory { name, meta, reply } => {
                let res = builder.add_directory(&name, meta);
                if let Err(e @ (EngineError::Io(_) | EngineError::DiskFull(_))) = &res {
                    failed = Some(fail(e.clone()));
                }
                let _ = reply.send(res);
            }
            Msg::Symlink {
                name,
                target,
                meta,
                reply,
            } => {
                let res = builder.add_symlink(&name, &target, meta);
                if let Err(e @ (EngineError::Io(_) | EngineError::DiskFull(_))) = &res {
                    failed = Some(fail(e.clone()));
                }
                let _ = reply.send(res);
            }
            Msg::Finish => {
                drop(rx);
                return match builder.finish() {
                    Ok(summary) => Ok(summary),
                    Err(e) => {
                        remove_partial(&path);
                        Err(fail(e))
                    }
                };
            }
        }
    }
    // Canal cerrado sin `Finish` (cancelación o error del lado async), o
    // `Finish` tras un fallo: el zip no es válido.
    drop(builder);
    remove_partial(&path);
    Err(failed.unwrap_or(EngineError::Cancelled))
}
