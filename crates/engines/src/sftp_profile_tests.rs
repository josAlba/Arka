//! Counts actual SFTP packets, rather than assuming a smaller buffer means fewer reads.

use russh_sftp::client::SftpSession;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn string(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(&(value.len() as u32).to_be_bytes());
    out.extend_from_slice(value);
}

async fn count_reads(config: russh_sftp::client::Config) -> usize {
    let (client, mut server) = tokio::io::duplex(4 * 1024 * 1024);
    let reads = Arc::new(AtomicUsize::new(0));
    let seen = reads.clone();
    let task = tokio::spawn(async move {
        while let Ok(len) = server.read_u32().await {
            let mut p = vec![0; len as usize];
            server.read_exact(&mut p).await.unwrap();
            let mut reply = Vec::new();
            if p[0] == 1 {
                reply.push(2);
                reply.extend_from_slice(&3u32.to_be_bytes());
            } else {
                let id = &p[1..5];
                match p[0] {
                    3 => {
                        reply.push(102);
                        reply.extend_from_slice(id);
                        string(&mut reply, b"h");
                    }
                    5 => {
                        seen.fetch_add(1, Ordering::Relaxed);
                        let offset = u64::from_be_bytes(p[10..18].try_into().unwrap());
                        if offset == 0 {
                            reply.push(103);
                            reply.extend_from_slice(id);
                            string(&mut reply, &[7; 10_000]);
                        } else {
                            reply.push(101);
                            reply.extend_from_slice(id);
                            reply.extend_from_slice(&1u32.to_be_bytes());
                            string(&mut reply, b"");
                            string(&mut reply, b"");
                        }
                    }
                    4 => {
                        reply.push(101);
                        reply.extend_from_slice(id);
                        reply.extend_from_slice(&0u32.to_be_bytes());
                        string(&mut reply, b"");
                        string(&mut reply, b"");
                    }
                    other => panic!("unexpected SFTP request {other}"),
                }
            }
            server.write_u32(reply.len() as u32).await.unwrap();
            server.write_all(&reply).await.unwrap();
        }
    });
    let session = SftpSession::new_with_config(client, config).await.unwrap();
    let mut file = session.open("/small").await.unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).await.unwrap();
    assert_eq!(bytes, vec![7; 10_000]);
    // CLOSE is a barrier: all speculative READs have reached the server before it.
    file.close().await.unwrap();
    let count = reads.load(Ordering::Relaxed);
    session.close().await.unwrap();
    task.abort();
    count
}

#[tokio::test]
async fn small_files_do_not_fill_the_pipeline_with_reads_past_eof() {
    assert_eq!(
        count_reads(Default::default()).await,
        17,
        "reproduce the old profile"
    );
    assert_eq!(count_reads(super::small_file_config()).await, 2);
}
