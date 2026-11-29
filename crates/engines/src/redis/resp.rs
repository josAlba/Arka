//! A minimal RESP2 client: commands as arrays of bulk strings, replies parsed into
//! [`Reply`]s. Enough for `AUTH`, `PING`, `INFO`, `BGSAVE`, `LASTSAVE` and `CONFIG GET`.

use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::common::{EngineError, Result};

/// A reply of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Status(String),
    Error(String),
    Integer(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<Reply>>),
}

impl Reply {
    /// The text of a status or bulk reply.
    #[must_use]
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Status(s) => Some(s.clone()),
            Self::Bulk(Some(b)) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
}

/// Most bytes of one bulk reply (an `INFO` is a few KB).
const MAX_BULK: usize = 16 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// One connection.
#[derive(Debug)]
pub struct RespClient {
    stream: BufReader<TcpStream>,
}

/// Encodes a command (never logged: `AUTH` carries the password).
fn encode(args: &[&[u8]]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        out.extend(format!("${}\r\n", a.len()).as_bytes());
        out.extend(*a);
        out.extend(b"\r\n");
    }
    out
}

fn protocol(msg: impl Into<String>) -> EngineError {
    EngineError::Protocol(format!("redis: {}", msg.into()))
}

/// The error of an `-ERR …` reply.
#[must_use]
pub fn reply_error(message: &str) -> EngineError {
    let upper = message.to_ascii_uppercase();
    let text = format!("redis: {message}");
    if upper.starts_with("WRONGPASS")
        || upper.starts_with("NOAUTH")
        || upper.contains("INVALID PASSWORD")
        || upper.contains("INVALID USERNAME-PASSWORD")
    {
        EngineError::Auth(text)
    } else if upper.starts_with("NOPERM") {
        EngineError::PermissionDenied(text)
    } else if upper.starts_with("LOADING") || upper.starts_with("BUSY") {
        EngineError::Lock(text)
    } else {
        EngineError::Protocol(text)
    }
}

impl RespClient {
    /// Connects to `host:port` and authenticates (`AUTH [user] password`) when there is a
    /// password.
    pub async fn connect(
        host: &str,
        port: u16,
        user: Option<&str>,
        password: Option<&SecretString>,
        timeout: Duration,
    ) -> Result<Self> {
        let address = format!("{host}:{port}");
        let tcp = tokio::time::timeout(timeout, TcpStream::connect(&address))
            .await
            .map_err(|_| EngineError::Timeout(format!("redis: connecting to {address}")))?
            .map_err(|e| EngineError::from_io(&e, &format!("redis {address}")))?;
        let _ = tcp.set_nodelay(true);
        let mut client = Self {
            stream: BufReader::new(tcp),
        };
        if let Some(password) = password {
            let pw = password.expose_secret().as_bytes();
            let reply = match user {
                Some(u) => client.call(&[b"AUTH", u.as_bytes(), pw]).await?,
                None => client.call(&[b"AUTH", pw]).await?,
            };
            if let Reply::Error(e) = reply {
                return Err(reply_error(&e));
            }
        }
        match client.call(&[b"PING"]).await? {
            Reply::Error(e) => Err(reply_error(&e)),
            _ => Ok(client),
        }
    }

    /// Sends a command and reads its reply (errors are returned as `Reply::Error`).
    pub async fn call(&mut self, args: &[&[u8]]) -> Result<Reply> {
        tokio::time::timeout(COMMAND_TIMEOUT, async {
            self.stream
                .get_mut()
                .write_all(&encode(args))
                .await
                .map_err(|e| EngineError::from_io(&e, "redis write"))?;
            self.read_reply(0).await
        })
        .await
        .map_err(|_| EngineError::Timeout("redis: the server did not answer".to_owned()))?
    }

    /// Like [`Self::call`], with `-ERR` turned into an error.
    pub async fn command(&mut self, args: &[&str]) -> Result<Reply> {
        let raw: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
        match self.call(&raw).await? {
            Reply::Error(e) => Err(reply_error(&e)),
            other => Ok(other),
        }
    }

    async fn line(&mut self) -> Result<String> {
        let mut line = Vec::new();
        let n = (&mut self.stream)
            .take(64 * 1024)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| EngineError::from_io(&e, "redis read"))?;
        if n == 0 {
            return Err(EngineError::Network(
                "redis: the server closed the connection".to_owned(),
            ));
        }
        if !line.ends_with(b"\r\n") {
            return Err(protocol("line without CRLF"));
        }
        line.truncate(line.len() - 2);
        Ok(String::from_utf8_lossy(&line).into_owned())
    }

    fn read_reply(&mut self, depth: u8) -> futures_util::future::BoxFuture<'_, Result<Reply>> {
        Box::pin(async move {
            if depth > 8 {
                return Err(protocol("nested too deep"));
            }
            let line = self.line().await?;
            let (kind, rest) = line
                .split_at_checked(1)
                .ok_or_else(|| protocol("empty reply"))?;
            Ok(match kind {
                "+" => Reply::Status(rest.to_owned()),
                "-" => Reply::Error(rest.to_owned()),
                ":" => Reply::Integer(rest.parse().map_err(|_| protocol("bad integer"))?),
                "$" => {
                    let len: i64 = rest.parse().map_err(|_| protocol("bad length"))?;
                    if len < 0 {
                        Reply::Bulk(None)
                    } else {
                        let len = usize::try_from(len)
                            .ok()
                            .filter(|l| *l <= MAX_BULK)
                            .ok_or_else(|| protocol("bulk reply too large"))?;
                        let mut data = vec![0u8; len + 2];
                        self.stream
                            .read_exact(&mut data)
                            .await
                            .map_err(|e| EngineError::from_io(&e, "redis read"))?;
                        data.truncate(len);
                        Reply::Bulk(Some(data))
                    }
                }
                "*" => {
                    let n: i64 = rest.parse().map_err(|_| protocol("bad array length"))?;
                    if n < 0 {
                        Reply::Array(None)
                    } else {
                        let n = usize::try_from(n)
                            .ok()
                            .filter(|n| *n <= 1024)
                            .ok_or_else(|| protocol("array too large"))?;
                        let mut items = Vec::with_capacity(n);
                        for _ in 0..n {
                            items.push(self.read_reply(depth + 1).await?);
                        }
                        Reply::Array(Some(items))
                    }
                }
                other => return Err(protocol(format!("unknown reply type {other:?}"))),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_bulk_arrays() {
        assert_eq!(
            encode(&[b"CONFIG", b"GET", b"dir"]),
            b"*3\r\n$6\r\nCONFIG\r\n$3\r\nGET\r\n$3\r\ndir\r\n".to_vec()
        );
    }

    #[test]
    fn errors_are_classified() {
        assert!(matches!(
            reply_error("WRONGPASS invalid username-password pair or user is disabled."),
            EngineError::Auth(_)
        ));
        assert!(matches!(
            reply_error("NOAUTH Authentication required."),
            EngineError::Auth(_)
        ));
        assert!(matches!(
            reply_error("NOPERM this user has no permissions to run the 'config' command"),
            EngineError::PermissionDenied(_)
        ));
        assert!(reply_error("LOADING Redis is loading the dataset in memory").is_transient());
    }

    #[tokio::test]
    async fn replies_are_parsed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 1024];
            // PING
            let _ = s.read(&mut buf).await.unwrap();
            s.write_all(b"+PONG\r\n").await.unwrap();
            // CONFIG GET dir
            let _ = s.read(&mut buf).await.unwrap();
            s.write_all(b"*2\r\n$3\r\ndir\r\n$14\r\n/var/lib/redis\r\n")
                .await
                .unwrap();
            // LASTSAVE
            let _ = s.read(&mut buf).await.unwrap();
            s.write_all(b":1700000000\r\n").await.unwrap();
            // nonsense
            let _ = s.read(&mut buf).await.unwrap();
            s.write_all(b"-ERR unknown command\r\n").await.unwrap();
        });
        let mut c = RespClient::connect("127.0.0.1", port, None, None, Duration::from_secs(5))
            .await
            .unwrap();
        let dir = c.command(&["CONFIG", "GET", "dir"]).await.unwrap();
        assert_eq!(
            dir,
            Reply::Array(Some(vec![
                Reply::Bulk(Some(b"dir".to_vec())),
                Reply::Bulk(Some(b"/var/lib/redis".to_vec()))
            ]))
        );
        assert_eq!(
            c.command(&["LASTSAVE"]).await.unwrap(),
            Reply::Integer(1_700_000_000)
        );
        assert!(c.command(&["NOPE"]).await.is_err());
        server.await.unwrap();
    }
}
