//! Resumable patch downloads: bytes go to `<file>.part` and a dropped connection picks up where
//! it stopped (HTTP Range). The finished file must match the manifest's size and SHA-256.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub async fn sha256_file(path: PathBuf) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(hex::encode(h.finalize()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Is `path` already the file the manifest describes?
pub async fn is_complete(path: &Path, size: u64, sha256: &str) -> bool {
    match tokio::fs::metadata(path).await {
        Ok(m) if m.len() == size => sha256_file(path.to_path_buf())
            .await
            .map(|h| h.eq_ignore_ascii_case(sha256))
            .unwrap_or(false),
        _ => false,
    }
}

/// Downloads `url` to `dest`. `progress` gets the bytes of this file on disk so far.
pub async fn fetch(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    size: u64,
    sha256: &str,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    if is_complete(dest, size, sha256).await {
        progress(size);
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let mut part_name = dest.file_name().unwrap_or_default().to_os_string();
    part_name.push(".part");
    let part = dest.with_file_name(part_name);

    fetch_part(client, url, &part, size, cancel, &mut progress).await?;

    let got = sha256_file(part.clone()).await?;
    if !got.eq_ignore_ascii_case(sha256) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!(
            "{} was corrupted in transit; try again",
            file_name(dest)
        ));
    }
    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| e.to_string())
}

/// Downloads `url` to `dest` as fetch does, without a checksum: for a file whose contents are
/// checked afterwards by whoever uses it. A finished `dest` of the right size is kept.
pub async fn fetch_unchecked(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    size: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    if tokio::fs::metadata(dest).await.is_ok_and(|m| m.len() == size) {
        progress(size);
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let mut part_name = dest.file_name().unwrap_or_default().to_os_string();
    part_name.push(".part");
    let part = dest.with_file_name(part_name);
    fetch_part(client, url, &part, size, cancel, &mut progress).await?;
    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| e.to_string())
}

/// Fills `part` to `size` bytes, resuming and retrying a few times.
async fn fetch_part(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    size: u64,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(u64),
) -> Result<(), String> {
    let mut attempts = 0;
    loop {
        match fetch_once(client, url, part, size, cancel, progress).await {
            Ok(()) => return Ok(()),
            Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
            Err(_) if attempts < 4 => {
                attempts += 1;
                tokio::time::sleep(std::time::Duration::from_secs(2 * attempts)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

async fn fetch_once(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    size: u64,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(u64),
) -> Result<(), String> {
    let mut have = tokio::fs::metadata(part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if have > size {
        have = 0;
    }
    let mut req = client.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?;
    let status = resp.status();
    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
    if !status.is_success()
        && !(have == size && status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE)
    {
        return Err(format!("the server answered {status} for {url}"));
    }
    if have == size && !status.is_success() {
        return Ok(());
    }

    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(part)
        .await
        .map_err(|e| format!("cannot write {}: {e}", part.display()))?;
    let mut done = if resumed { have } else { 0 };
    progress(done);

    let mut body = resp.bytes_stream();
    while let Some(piece) = body.next().await {
        if cancel.load(Ordering::Relaxed) {
            file.flush().await.ok();
            return Err("cancelled".into());
        }
        let piece = piece.map_err(|e| format!("download interrupted: {e}"))?;
        file.write_all(&piece)
            .await
            .map_err(|e| format!("cannot write {}: {e}", part.display()))?;
        done += piece.len() as u64;
        progress(done);
    }
    file.flush().await.map_err(|e| e.to_string())?;
    if done != size {
        return Err(format!("download stopped at {done} of {size} bytes"));
    }
    Ok(())
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Serves `data` over HTTP: the first answer stops partway, later ones honour Range.
    fn serve(data: Vec<u8>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/p.patch", l.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for (n, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let got = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..got]).to_string();
                let start: usize = req
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(|r| r.trim_end_matches('-').parse().unwrap())
                    })
                    .unwrap_or(0);
                log.lock().unwrap().push(format!("{start}"));
                let body = &data[start..];
                let head = if start > 0 {
                    format!("HTTP/1.1 206 Partial\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\n\r\n", body.len(), data.len() - 1, data.len())
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
                };
                let _ = s.write_all(head.as_bytes());
                let cut = if n == 0 { body.len() / 2 } else { body.len() };
                let _ = s.write_all(&body[..cut]);
            }
        });
        (url, seen)
    }

    fn dest(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("xivlauncher-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("p.patch")
    }

    #[tokio::test]
    async fn resumes_a_dropped_download_and_checks_it() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let sha = hex::encode(Sha256::digest(&data));
        let (url, seen) = serve(data.clone());
        let out = dest("resume");
        let client = reqwest::Client::new();
        let mut last = 0;
        fetch(
            &client,
            &url,
            &out,
            data.len() as u64,
            &sha,
            &AtomicBool::new(false),
            |n| last = n,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), data);
        assert_eq!(last, data.len() as u64);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0], "0");
        assert!(seen[1].parse::<usize>().unwrap() > 0, "{seen:?}");
        // already there: nothing fetched
        assert!(is_complete(&out, data.len() as u64, &sha).await);
    }

    #[tokio::test]
    async fn refuses_a_file_that_does_not_match() {
        let data = vec![1u8; 1000];
        let (url, _) = serve(data.clone());
        let out = dest("corrupt");
        let wrong = hex::encode(Sha256::digest(b"other"));
        let e = fetch(
            &reqwest::Client::new(),
            &url,
            &out,
            1000,
            &wrong,
            &AtomicBool::new(false),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(e.contains("corrupted"), "{e}");
        assert!(!out.exists());
    }
}
