//! Loopback PostgreSQL proxy that removes one committed settlement acknowledgement.
//!
//! Only the isolated test pool traverses it. No shared backend is killed.
//! Protocol framing follows PostgreSQL 17 section 53.7 (Message Formats).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub(super) struct Proxy {
    pub url: String,
    dropped: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
    fail_confirmation: Arc<AtomicBool>,
}

impl Proxy {
    pub async fn start(url: &str) -> Self {
        Self::start_matching(
            url,
            "UPDATE oxsum.usage_recovery SET observed=$2,closed_at=$3",
        )
        .await
    }

    pub async fn start_matching(url: &str, marker: &'static str) -> Self {
        Self::start_options(url, marker, false).await
    }

    pub async fn start_options(url: &str, marker: &'static str, fail_confirmation: bool) -> Self {
        let fail_confirmation = Arc::new(AtomicBool::new(fail_confirmation));
        let gate = fail_confirmation.clone();
        let mut url = reqwest::Url::parse(url).unwrap();
        let host = url.host_str().unwrap().to_owned();
        assert!(matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1"));
        let port = url.port().unwrap_or(5432);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        url.set_host(Some("127.0.0.1")).unwrap();
        url.set_port(Some(listener.local_addr().unwrap().port()))
            .unwrap();
        url.set_query(Some("sslmode=disable"));
        let dropped = Arc::new(AtomicUsize::new(0));
        let counter = dropped.clone();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (client, _) = accepted.unwrap();
                        let host = host.clone();
                        let counter = counter.clone();
                        let gate = gate.clone();
                        connections.spawn(async move {
                            let _ = forward(client, &host, port, counter, marker, gate).await;
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self {
            url: url.into(),
            dropped,
            task,
            fail_confirmation,
        }
    }

    #[allow(dead_code, reason = "used by the process-level Cala rehearsal")]
    pub fn allow_confirmation(&self) {
        self.fail_confirmation.store(false, Ordering::SeqCst);
    }

    pub fn lost_acknowledgements(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn packet(reader: &mut (impl AsyncRead + Unpin)) -> std::io::Result<(u8, Vec<u8>)> {
    let tag = reader.read_u8().await?;
    let length = reader.read_u32().await?;
    if !(4..=16 * 1024 * 1024).contains(&length) {
        return Err(std::io::Error::other("unexpected fixture protocol length"));
    }
    let mut body = vec![0; (length - 4) as usize];
    reader.read_exact(&mut body).await?;
    Ok((tag, body))
}

async fn forward(
    mut client: TcpStream,
    host: &str,
    port: u16,
    dropped: Arc<AtomicUsize>,
    marker: &str,
    fail_confirmation: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut server = TcpStream::connect((host, port)).await?;
    client.set_nodelay(true)?;
    server.set_nodelay(true)?;
    // Startup has a length but no tag. TLS is disabled only on this fixture pool.
    let length = client.read_u32().await?;
    if !(8..=16 * 1024).contains(&length) {
        return Err(std::io::Error::other("unexpected startup"));
    }
    let mut startup = vec![0; (length - 4) as usize];
    client.read_exact(&mut startup).await?;
    server.write_u32(length).await?;
    server.write_all(&startup).await?;
    let (mut cr, mut cw) = client.into_split();
    let (mut sr, mut sw) = server.into_split();
    let closing = AtomicBool::new(false);
    let send = async {
        loop {
            let (tag, body) = packet(&mut cr).await?;
            if dropped.load(Ordering::SeqCst) > 0
                && fail_confirmation.load(Ordering::SeqCst)
                && matches!(tag, b'P' | b'Q' | b'E')
            {
                return Ok(());
            }
            if matches!(tag, b'P' | b'Q') {
                let sql = String::from_utf8_lossy(&body);
                if sql.contains(marker) {
                    closing.store(true, Ordering::SeqCst);
                }
            }
            sw.write_u8(tag).await?;
            sw.write_u32(body.len() as u32 + 4).await?;
            sw.write_all(&body).await?;
        }
        #[allow(unreachable_code)]
        Ok::<(), std::io::Error>(())
    };
    let receive = async {
        loop {
            let (tag, body) = packet(&mut sr).await?;
            if tag == b'C'
                && body == b"COMMIT\0"
                && closing.swap(false, Ordering::SeqCst)
                && dropped
                    .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                // PostgreSQL completed COMMIT; SQLx never sees its acknowledgement.
                return Ok(());
            }
            cw.write_u8(tag).await?;
            cw.write_u32(body.len() as u32 + 4).await?;
            cw.write_all(&body).await?;
        }
    };
    tokio::select! { result = send => result, result = receive => result }
}
