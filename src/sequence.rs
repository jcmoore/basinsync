//! Bucket-proven sequence sentinels, tombstones, and publication postconditions.
use crate::object_read::Retrying;
use anyhow::{Context, Result, ensure};
use axum::http::{HeaderMap, header};
use s3::{Bucket, request::ResponseData};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, OnceLock},
};

pub const REFERENCE_KEY: &str = "kernelspace/sentinel/empty";

/// `BASINSYNC_MARGIN_RETRY_LIMIT`: margin retries for one publication, or one
/// republication of another writer's entry.
static MARGIN_RETRY_LIMIT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(15);
pub fn set_margin_retry_limit(limit: u32) {
    MARGIN_RETRY_LIMIT.store(limit, std::sync::atomic::Ordering::Relaxed);
}
fn margin_retry_limit() -> u32 {
    MARGIN_RETRY_LIMIT.load(std::sync::atomic::Ordering::Relaxed)
}
fn exhausted(key: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "publication of {key} still has the empty reference ETag after {} margin retries",
        margin_retry_limit()
    )
}
/// Positions whose republication spent the limit: this server's own next
/// publication there may replace the entry still in progress.
static ABANDONED: OnceLock<Mutex<BTreeSet<(String, String)>>> = OnceLock::new();
fn abandoned() -> &'static Mutex<BTreeSet<(String, String)>> {
    ABANDONED.get_or_init(Default::default)
}
fn position(bucket: &Bucket, key: &str) -> (String, String) {
    (bucket.name(), key.to_owned())
}
#[derive(Clone)]
struct References {
    empty: String,
    tombstone: Vec<u8>,
    margin: Vec<u8>,
}
static REFERENCES: OnceLock<Mutex<BTreeMap<String, References>>> = OnceLock::new();
fn references() -> &'static Mutex<BTreeMap<String, References>> {
    REFERENCES.get_or_init(Default::default)
}
fn cached<T>(bucket: &Bucket, read: impl FnOnce(&References) -> T) -> Result<T> {
    references()
        .lock()
        .unwrap()
        .get(&bucket.url())
        .map(read)
        .context("bucket sentinel is not initialized")
}
pub fn reference(bucket: &Bucket) -> Result<String> {
    cached(bucket, |proof| proof.empty.clone())
}
pub fn tombstone(bucket: &Bucket) -> Result<Vec<u8>> {
    cached(bucket, |proof| proof.tombstone.clone())
}
pub fn margin(bucket: &Bucket) -> Result<Vec<u8>> {
    cached(bucket, |proof| proof.margin.clone())
}
fn etag(response: &ResponseData) -> Result<String> {
    response
        .headers()
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
        .map(|(_, value)| value)
        .context("successful sequence write has no ETag")
}
async fn probe(bucket: &Bucket, key: &str, bytes: &[u8]) -> Result<String> {
    let result = bucket
        .put_object_with_headers(key, bytes, Some(crate::epilogue::conditional_headers()))
        .await;
    let existing = crate::object_read::if_present(bucket)?
        .get_retrying(key)
        .await?;
    ensure!(
        existing.status_code() == 200 && existing.as_slice() == bytes,
        "invalid bucket reference {key}: {result:?}"
    );
    etag(&existing)
}

/// Probe actual provider validators. A tombstone must stay below the EnvBuf floor.
pub async fn initialize(bucket: &Bucket) -> Result<String> {
    let result = bucket
        .put_object_with_headers(
            REFERENCE_KEY,
            &[],
            Some(crate::epilogue::conditional_headers()),
        )
        .await;
    let (head, status) = crate::object_read::if_present(bucket)?
        .head_retrying(REFERENCE_KEY)
        .await?;
    ensure!(
        status == 200 && head.content_length == Some(0),
        "invalid empty sentinel reference: {result:?}"
    );
    let empty = head.e_tag.context("empty sentinel reference has no ETag")?;
    let mut chosen = None;
    for length in (2..16).step_by(2) {
        let bytes = [0xde, 0xad].repeat(length / 2);
        if probe(
            bucket,
            &format!("kernelspace/sentinel/tombstone/{length}"),
            &bytes,
        )
        .await?
            != empty
        {
            chosen = Some(bytes);
            break;
        }
    }
    let tombstone =
        chosen.context("no distinct tombstone below 16 bytes; refusing 16-byte tombstone")?;
    let mut chosen = None;
    for counter in 1u8..=7 {
        let mut bytes = vec![];
        crate::envbuf::append(&mut bytes, &[counter], crate::envbuf::MARGIN)?;
        if probe(
            bucket,
            &format!("kernelspace/sentinel/margin/{counter}"),
            &bytes,
        )
        .await?
            != empty
        {
            chosen = Some(bytes);
            break;
        }
    }
    let margin = chosen.context("cannot distinguish margin with u8 counters 1–7 from sentinel")?;
    references().lock().unwrap().insert(
        bucket.url(),
        References {
            empty: empty.clone(),
            tombstone,
            margin,
        },
    );
    Ok(empty)
}

/// Zero-byte sentinels may be adopted by another writer, and so may an entry
/// still in progress whose republication this server gave up on; never tombstones.
pub async fn replacement(
    bucket: &Bucket,
    key: &str,
    mut headers: HeaderMap,
) -> Result<Option<HeaderMap>> {
    let (head, status) = crate::object_read::if_present(bucket)?
        .head_retrying(key)
        .await?;
    match status {
        200 if head.content_length == Some(0)
            || (head.e_tag.as_deref() == Some(reference(bucket)?.as_str())
                && abandoned()
                    .lock()
                    .map_err(|_| anyhow::anyhow!("abandoned positions are poisoned"))?
                    .contains(&position(bucket, key))) =>
        {
            headers.remove(header::IF_NONE_MATCH);
            headers.insert(
                header::IF_MATCH,
                head.e_tag.context("sentinel has no ETag")?.parse()?,
            );
            Ok(Some(headers))
        }
        200 | 404 | 412 => Ok(None),
        _ => anyhow::bail!("sentinel HEAD returned HTTP {status}"),
    }
}
async fn send(
    bucket: &Bucket,
    key: &str,
    bytes: &[u8],
    headers: HeaderMap,
) -> Result<ResponseData> {
    ensure!(
        bytes.len() >= 16,
        "published sequence entry is below the EnvBuf floor"
    );
    if reference(bucket).is_err() {
        initialize(bucket).await?;
    }
    let response = bucket
        .put_object_with_headers(key, bytes, Some(headers.clone()))
        .await?;
    if response.status_code() == 412
        && let Some(headers) = replacement(bucket, key, headers).await?
    {
        return Ok(bucket
            .put_object_with_headers(key, bytes, Some(headers))
            .await?);
    }
    Ok(response)
}

/// For opaque legacy entries, fail closed if the response aliases the sentinel.
pub async fn put(
    bucket: &Bucket,
    key: &str,
    bytes: &[u8],
    headers: HeaderMap,
) -> Result<ResponseData> {
    let response = send(bucket, key, bytes, headers).await?;
    if (200..300).contains(&response.status_code()) {
        ensure!(
            etag(&response)? != reference(bucket)?,
            "published data shares the empty sentinel validator"
        );
    }
    Ok(response)
}

pub async fn put_entry(
    bucket: &Bucket,
    key: impl AsRef<str>,
    bytes: &[u8],
    headers: HeaderMap,
) -> Result<ResponseData> {
    if bytes.starts_with(b"enV") {
        put_feed(bucket, key.as_ref(), bytes, headers).await
    } else {
        put(bucket, key.as_ref(), bytes, headers).await
    }
}

/// Standalone signs use the bucket-proven u8 counter and stay one envelope.
pub async fn put_margin(
    bucket: &Bucket,
    key: &str,
    mut headers: HeaderMap,
) -> Result<ResponseData> {
    let chosen = margin(bucket)?;
    let start = crate::envbuf::at(&chosen, 0)?.content[0];
    for counter in start..=7 {
        let mut bytes = vec![];
        crate::envbuf::append(&mut bytes, &[counter], crate::envbuf::MARGIN)?;
        let response = send(bucket, key, &bytes, headers.clone()).await?;
        if !(200..300).contains(&response.status_code()) || etag(&response)? != reference(bucket)? {
            return Ok(response);
        }
        headers.remove(header::IF_NONE_MATCH);
        headers.insert(header::IF_MATCH, reference(bucket)?.parse()?);
    }
    anyhow::bail!("standalone margin exhausted u8 counters 1–7")
}

fn retry_margin(counter: &mut u64) -> Result<Vec<u8>> {
    let next = counter.checked_add(1).context("margin counter exhausted")?;
    let mut bytes = vec![];
    crate::envbuf::append_counter_margin(&mut bytes, next)?;
    *counter = next;
    Ok(bytes)
}

/// Only the writer that observed a collision may replace its own colliding payload.
pub async fn put_feed(
    bucket: &Bucket,
    key: &str,
    bytes: &[u8],
    headers: HeaderMap,
) -> Result<ResponseData> {
    Ok(put_feed_returning(bucket, key, bytes, headers).await?.0)
}

pub async fn put_feed_returning<'a>(
    bucket: &Bucket,
    key: &str,
    bytes: &'a [u8],
    mut headers: HeaderMap,
) -> Result<(ResponseData, Cow<'a, [u8]>)> {
    let tail = crate::envbuf::before(bytes, bytes.len())?;
    let mut bytes = Cow::Borrowed(bytes);
    let (margin_range, mut counter) =
        if tail.format == crate::envbuf::MARGIN && tail.content.len() == 8 {
            (
                tail.start..tail.end,
                u64::from_le_bytes(tail.content.try_into()?),
            )
        } else {
            let original_length = bytes.len();
            crate::envbuf::append_counter_margin(bytes.to_mut(), 0)?;
            (original_length..bytes.len(), 0)
        };
    let mut retries = 0;
    loop {
        let response = send(bucket, key, &bytes, headers.clone()).await?;
        if !(200..300).contains(&response.status_code()) || etag(&response)? != reference(bucket)? {
            return Ok((response, bytes));
        }
        // The entry stays in progress; another writer may still republish it.
        ensure!(retries < margin_retry_limit(), exhausted(key));
        retries += 1;
        let margin = retry_margin(&mut counter)?;
        ensure!(
            margin.len() == margin_range.len(),
            "counter margin size changed"
        );
        bytes.to_mut()[margin_range.clone()].copy_from_slice(&margin);
        headers.remove(header::IF_NONE_MATCH);
        headers.insert(header::IF_MATCH, reference(bucket)?.parse()?);
    }
}

/// The same entry with its trailing margin's counter advanced by one, or with
/// a counter margin appended when it does not end in one.
fn advance_margin(bytes: &[u8]) -> Result<Vec<u8>> {
    let tail = crate::envbuf::before(bytes, bytes.len())?;
    let start = tail.content_start;
    let counter = match *tail.content {
        [counter] if tail.format == crate::envbuf::MARGIN => {
            ensure!(counter < 7, "standalone margin exhausted u8 counters 1–7");
            vec![counter + 1]
        }
        [_, _, _, _, _, _, _, _] if tail.format == crate::envbuf::MARGIN => {
            u64::from_le_bytes(tail.content.try_into()?)
                .checked_add(1)
                .context("margin counter exhausted")?
                .to_le_bytes()
                .to_vec()
        }
        _ => {
            let mut bytes = bytes.to_vec();
            crate::envbuf::append_counter_margin(&mut bytes, 0)?;
            return Ok(bytes);
        }
    };
    let mut bytes = bytes.to_vec();
    bytes[start..start + counter.len()].copy_from_slice(&counter);
    Ok(bytes)
}

/// Whether `key` holds a published entry, first republishing one whose ETag
/// still equals the empty reference. Its writer may have died before its own
/// margin retry, and any writer that saw an earlier sentinel could replace it,
/// so it is not safe to build on. Only the trailing margin changes. Losing that race
/// means another writer republished or replaced it: read again and take what
/// is there. After `BASINSYNC_MARGIN_RETRY_LIMIT` republications that still
/// collide, the position counts as unpublished, without failing, and this
/// server's next publication there may replace the entry.
pub async fn settle(bucket: &Bucket, key: &str) -> Result<bool> {
    let empty = reference(bucket)?;
    let reader = crate::object_read::if_present(bucket)?;
    let mut probe = reader.clone();
    probe.add_header("if-none-match", &empty);
    let mut republished = 0;
    loop {
        // 304 for the empty ETag; a provider may ignore the condition.
        let (head, status) = probe.head_retrying(key).await?;
        match status {
            200 if head.content_length == Some(0) => return Ok(false),
            200 if head.e_tag.as_deref() != Some(empty.as_str()) => return Ok(true),
            200 | 304 => {}
            404 | 412 => return Ok(false),
            _ => anyhow::bail!("sequence HEAD returned HTTP {status}"),
        }
        let object = reader.get_retrying(key).await?;
        match object.status_code() {
            200 if object.as_slice().is_empty() => return Ok(false),
            200 if etag(&object)? != empty => return Ok(true),
            200 => {}
            404 | 412 => return Ok(false),
            status => anyhow::bail!("sequence GET returned HTTP {status}"),
        }
        if republished == margin_retry_limit() {
            tracing::warn!(key, republished, "left a publication in progress");
            abandoned()
                .lock()
                .map_err(|_| anyhow::anyhow!("abandoned positions are poisoned"))?
                .insert(position(bucket, key));
            return Ok(false);
        }
        republished += 1;
        let mut headers = HeaderMap::new();
        for (name, value) in object.headers() {
            if name.to_ascii_lowercase().starts_with("x-amz-meta-") {
                headers.insert(
                    header::HeaderName::from_bytes(name.as_bytes())?,
                    value.parse()?,
                );
            }
        }
        headers.insert(header::IF_MATCH, empty.parse()?);
        let bytes = advance_margin(object.as_slice())?;
        let response = bucket
            .put_object_with_headers(key, &bytes, Some(headers))
            .await?;
        tracing::warn!(
            key,
            status = response.status_code(),
            "republished a publication in progress"
        );
        // Success may collide again, and 404, 409 and 412 mean someone else
        // wrote first: either way, look at what is stored now.
        ensure!(
            matches!(response.status_code(), 200..=299 | 404 | 409 | 412),
            "republication returned HTTP {}",
            response.status_code()
        );
    }
}

/// Single-PUT files stay on disk; collision retries replace one counter margin.
pub async fn put_file(
    bucket: &Bucket,
    key: &str,
    path: &std::path::Path,
    mut headers: HeaderMap,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(path).await?;
    let length = file.metadata().await?.len();
    let margin_length = crate::envbuf::encoded_length(8)?;
    ensure!(
        length >= 16 + margin_length,
        "feed file lacks its trailing counter margin"
    );
    file.seek(std::io::SeekFrom::End(-i64::try_from(margin_length)?))
        .await?;
    let mut tail = vec![0u8; usize::try_from(margin_length)?];
    file.read_exact(&mut tail).await?;
    let tail = crate::envbuf::at(&tail, 0)?;
    ensure!(
        tail.format == crate::envbuf::MARGIN && tail.content.len() == 8,
        "feed file lacks its trailing counter margin"
    );
    let original_length = length - margin_length;
    let mut counter = u64::from_le_bytes(tail.content.try_into()?);
    drop(file);
    let mut retries = 0;
    loop {
        let length = tokio::fs::metadata(path).await?.len();
        ensure!(
            length >= 16,
            "published sequence entry is below the EnvBuf floor"
        );
        headers.insert(header::CONTENT_LENGTH, length.to_string().parse()?);
        let signed = headers
            .iter()
            .map(|(name, value)| Ok((name.to_string(), value.to_str()?.to_owned())))
            .collect::<Result<_>>()?;
        let access = crate::range_get::signed_request(bucket, key, "PUT", signed).await?;
        let mut request = bucket
            .http_client()
            .put(&access.url)
            .body(tokio::fs::File::open(path).await?);
        for (name, value) in access.headers {
            request = request.header(name, value);
        }
        if let Some(timeout) = bucket.request_timeout {
            request = request.timeout(timeout);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        let observed = response
            .headers()
            .get("etag")
            .map(|value| value.to_str().map(str::to_owned))
            .transpose()?;
        response.bytes().await?;
        if status == 412
            && let Some(retry) = replacement(bucket, key, headers.clone()).await?
        {
            headers = retry;
            continue;
        }
        ensure!(status == 200, "sequence PUT returned HTTP {status}");
        if observed.context("successful sequence write has no ETag")? != reference(bucket)? {
            return Ok(());
        }
        ensure!(retries < margin_retry_limit(), exhausted(key));
        retries += 1;
        use tokio::io::{AsyncSeekExt, AsyncWriteExt};
        let mut file = tokio::fs::OpenOptions::new().write(true).open(path).await?;
        file.seek(std::io::SeekFrom::Start(original_length)).await?;
        file.write_all(&retry_margin(&mut counter)?).await?;
        file.flush().await?;
        headers.remove(header::IF_NONE_MATCH);
        headers.insert(header::IF_MATCH, reference(bucket)?.parse()?);
    }
}

#[cfg(test)]
mod mbt;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_margin_covers_u64_without_wrapping() -> Result<()> {
        let mut counter = u64::MAX - 1;
        let bytes = retry_margin(&mut counter)?;
        let envelope = crate::envbuf::at(&bytes, 0)?;
        assert_eq!(envelope.format, crate::envbuf::MARGIN);
        assert_eq!(envelope.end, 24);
        assert_eq!(envelope.content, &u64::MAX.to_le_bytes());
        assert!(retry_margin(&mut counter).is_err());
        Ok(())
    }

    #[test]
    fn republication_changes_only_the_margin() -> Result<()> {
        let mut feed = vec![];
        crate::envbuf::append(&mut feed, b"entry", 0)?;
        let body = feed.len();
        // A feed that does not end in a margin gains one, and keeps its bytes.
        let appended = advance_margin(&feed)?;
        assert_eq!(appended[..body], feed[..]);
        let margin = crate::envbuf::before(&appended, appended.len())?;
        assert_eq!((margin.start, margin.content), (body, &[0; 8][..]));
        assert_eq!(advance_margin(&appended)?.len(), appended.len());
        crate::envbuf::append_counter_margin(&mut feed, 41)?;
        let advanced = advance_margin(&feed)?;
        assert_eq!(advanced[..body], feed[..body]);
        let margin = crate::envbuf::before(&advanced, advanced.len())?;
        assert_eq!(margin.content, &42u64.to_le_bytes());

        // A margin elsewhere is left alone.
        let mut inner = feed.clone();
        crate::envbuf::append(&mut inner, b"later", 0)?;
        assert_eq!(advance_margin(&inner)?[..inner.len()], inner[..]);
        // Bytes that are not a feed cannot be republished.
        assert!(advance_margin(b"not an envelope feed....").is_err());

        let mut sign = vec![];
        crate::envbuf::append(&mut sign, &[6], crate::envbuf::MARGIN)?;
        let sign = advance_margin(&sign)?;
        assert_eq!(crate::envbuf::at(&sign, 0)?.content, &[7]);
        assert!(advance_margin(&sign).is_err());

        let mut last = vec![];
        crate::envbuf::append_counter_margin(&mut last, u64::MAX)?;
        assert!(advance_margin(&last).is_err());
        Ok(())
    }
}
