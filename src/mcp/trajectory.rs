use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncWrite, AsyncWriteExt};

pub const TRAJECTORIES_SUBDIR: &str = "trajectories";

#[derive(Debug, Serialize)]
pub struct TrajectoryEntry {
    pub timestamp: DateTime<Utc>,
    pub task_id: crate::models::TaskId,
    pub method: String,
    pub args: Value,
    pub result: Value,
    pub duration_ms: u64,
}

const SCHEMA_VERSION: &str = "2.0.0";

/// Numeric IDs in retained audit logs have no implicit mapping to live tasks.
#[derive(Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(untagged, expecting = "an integer or canonical UUIDv7 task_id")]
pub enum TrajectoryTaskId {
    Legacy(i64),
    Uuid(crate::models::TaskId),
}

#[derive(Debug, serde::Deserialize)]
pub struct RecordedEntry {
    #[serde(deserialize_with = "read_version")]
    pub schema_version: String,
    pub timestamp: DateTime<Utc>,
    pub task_id: TrajectoryTaskId,
    pub method: String,
    pub args: Value,
    pub result: Value,
    pub duration_ms: u64,
}

fn read_version<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    use serde::Deserialize;
    String::deserialize(input)
        .map_err(|e| serde::de::Error::custom(format!("invalid schema_version: {e}")))
}

/// Read one JSONL record. The UUID cutover predates the version bump, so
/// even within a single file the version must be checked on each line.
pub fn read_entry(line: &str) -> anyhow::Result<RecordedEntry> {
    let entry: RecordedEntry =
        serde_json::from_str(line).map_err(|e| anyhow::anyhow!("invalid trajectory entry: {e}"))?;
    match entry.schema_version.as_str() {
        "1.0.0" => Ok(entry),
        SCHEMA_VERSION if matches!(entry.task_id, TrajectoryTaskId::Uuid(_)) => Ok(entry),
        SCHEMA_VERSION => anyhow::bail!("expected a UUIDv7 task_id for {SCHEMA_VERSION}"),
        other => anyhow::bail!("unsupported trajectory schema_version {other:?}"),
    }
}

/// Longest `result` kept per entry, in serialised bytes. A longer one is
/// replaced by its truncated text, so one huge tool result cannot bloat the
/// file or make a single append large enough to interleave with another.
pub const MAX_RESULT_BYTES: usize = 64 * 1024;
const TRUNCATED_MARKER: &str = "…[truncated]";

/// How long a task's trajectory file is kept after its last write.
pub const RETENTION: std::time::Duration = std::time::Duration::from_secs(90 * 86_400);

fn capped_result(result: &Value) -> Value {
    let text = result.to_string();
    if text.len() <= MAX_RESULT_BYTES {
        return result.clone();
    }
    let mut end = MAX_RESULT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Value::String(format!("{}{TRUNCATED_MARKER}", &text[..end]))
}

/// Deletes `*.jsonl` files under the trajectories dir not written for `max_age`.
/// Best effort: a file it cannot inspect or remove stays.
pub async fn prune_older_than(data_dir: &Path, max_age: std::time::Duration) {
    let dir = data_dir.join(TRAJECTORIES_SUBDIR);
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "an entry whose age cannot be read is not stale, so it is kept"
        )]
        let stale = entry
            .metadata()
            .await
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if stale {
            if let Err(e) = tokio::fs::remove_file(&path).await {
                tracing::warn!(error = ?e, path = %path.display(), "failed to prune trajectory file");
            }
        }
    }
}

/// Runs [`prune_older_than`] once per process, on the first append.
static PRUNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub async fn append_entry(data_dir: &Path, entry: &TrajectoryEntry) {
    let trajectories_dir = data_dir.join(TRAJECTORIES_SUBDIR);
    if let Err(e) = tokio::fs::create_dir_all(&trajectories_dir).await {
        tracing::warn!(error = ?e, path = %trajectories_dir.display(), "failed to create trajectories dir");
        return;
    }
    if !PRUNED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        prune_older_than(data_dir, RETENTION).await;
    }
    let path = trajectories_dir.join(format!("{}.jsonl", entry.task_id));
    let file = match tokio::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = ?e, path = %path.display(), "failed to open trajectory file");
            return;
        }
    };
    #[derive(Serialize)]
    struct WithVersion<'a> {
        schema_version: &'static str,
        timestamp: DateTime<Utc>,
        task_id: crate::models::TaskId,
        method: &'a str,
        args: &'a Value,
        result: Value,
        duration_ms: u64,
    }
    let payload = WithVersion {
        schema_version: SCHEMA_VERSION,
        timestamp: entry.timestamp,
        task_id: entry.task_id,
        method: &entry.method,
        args: &entry.args,
        result: capped_result(&entry.result),
        duration_ms: entry.duration_ms,
    };
    match serde_json::to_string(&payload) {
        Ok(mut line) => {
            line.push('\n');
            if let Err(e) = write_and_flush(file, line.as_bytes()).await {
                tracing::warn!(error = ?e, path = %path.display(), "failed to write or flush trajectory entry");
            }
        }
        Err(e) => {
            tracing::warn!(error = ?e, "failed to serialize trajectory entry");
        }
    }
}

/// Writes `line` and flushes before returning. `tokio::fs::File::write_all`
/// completing does not mean the bytes reached the OS — the write can still
/// be sitting in an internal buffer, and `File`'s `Drop` only best-effort
/// (un-awaited) flushes it, racing with anything that reads the file next.
/// An explicit, awaited `flush()` closes that window.
async fn write_and_flush<W: AsyncWrite + Unpin>(mut writer: W, line: &[u8]) -> std::io::Result<()> {
    writer.write_all(line).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::{json, Value};
    use tempfile::tempdir;

    fn make_entry(method: &str) -> TrajectoryEntry {
        TrajectoryEntry {
            timestamp: Utc::now(),
            task_id: crate::models::TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
            method: method.to_string(),
            args: json!({"task_id": 42}),
            result: json!({"content": [{"type": "text", "text": "ok"}]}),
            duration_ms: 10,
        }
    }

    #[tokio::test]
    async fn append_creates_file_with_valid_json_line() {
        let dir = tempdir().unwrap();
        let entry = make_entry("task_update");
        append_entry(dir.path(), &entry).await;
        let content = tokio::fs::read_to_string(
            dir.path()
                .join(TRAJECTORIES_SUBDIR)
                .join("0194ed5b-f38a-71a7-93fe-7d246f201bae.jsonl"),
        )
        .await
        .unwrap();
        assert!(!content.is_empty());
        let parsed: Value = serde_json::from_str(content.trim()).unwrap();
        assert_eq!(parsed["schema_version"], "2.0.0");
        assert_eq!(parsed["task_id"], "0194ed5b-f38a-71a7-93fe-7d246f201bae");
        assert_eq!(parsed["method"], "task_update");
        assert_eq!(parsed["duration_ms"], 10);
    }

    #[tokio::test]
    async fn retained_and_mixed_trajectories_are_read_per_line() {
        let dir = tempdir().unwrap();
        let logs = dir.path().join(TRAJECTORIES_SUBDIR);
        std::fs::create_dir(&logs).unwrap();
        let entry = make_entry("task_update");
        let mut old = serde_json::to_value(&entry).unwrap();
        old["schema_version"] = json!("1.0.0");
        let uuid_log = logs.join(format!("{}.jsonl", entry.task_id));
        std::fs::write(&uuid_log, format!("{old}\n")).unwrap();
        old["task_id"] = json!(42);
        let numeric_log = logs.join("42.jsonl");
        std::fs::write(&numeric_log, format!("{old}\n")).unwrap();

        append_entry(dir.path(), &entry).await;
        let numeric = std::fs::read_to_string(numeric_log).unwrap();
        assert_eq!(numeric, format!("{old}\n"));
        assert_eq!(
            read_entry(&numeric).unwrap().task_id,
            TrajectoryTaskId::Legacy(42)
        );
        let mixed = std::fs::read_to_string(uuid_log).unwrap();
        let entries: Vec<_> = mixed
            .lines()
            .map(|line| read_entry(line).unwrap())
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].schema_version, "1.0.0");
        assert_eq!(entries[1].schema_version, "2.0.0");
        assert!(entries
            .iter()
            .all(|e| e.task_id == TrajectoryTaskId::Uuid(entry.task_id)));
    }

    #[test]
    fn unreadable_trajectory_entries_explain_the_version_or_id_error() {
        let mut line = serde_json::to_value(make_entry("task_update")).unwrap();
        for (version, id, reason) in [
            (json!("1.0.0"), json!("42"), "task_id"),
            (json!("1.0.0"), json!(1.5), "task_id"),
            (json!("2.0.0"), json!(42), "task_id"),
            (json!("2.0.0"), json!("bad"), "task_id"),
            (json!("3.0.0"), json!(42), "schema_version"),
            (Value::Null, json!(42), "schema_version"),
        ] {
            line["schema_version"] = version;
            line["task_id"] = id;
            let error = read_entry(&line.to_string()).unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[tokio::test]
    async fn an_oversized_result_is_capped_and_marked() {
        let dir = tempdir().unwrap();
        let mut entry = make_entry("task_search");
        let big = "é".repeat(MAX_RESULT_BYTES);
        entry.result = json!({"content": [{"type": "text", "text": big}]});
        append_entry(dir.path(), &entry).await;
        let content = tokio::fs::read_to_string(
            dir.path()
                .join(TRAJECTORIES_SUBDIR)
                .join("0194ed5b-f38a-71a7-93fe-7d246f201bae.jsonl"),
        )
        .await
        .unwrap();
        assert!(
            content.len() < MAX_RESULT_BYTES * 2 + 1024,
            "line was not capped"
        );
        let parsed: Value = serde_json::from_str(content.trim()).unwrap();
        let result = parsed["result"].as_str().unwrap();
        assert!(result.ends_with(TRUNCATED_MARKER));
        assert_eq!(parsed["method"], "task_search");
    }

    #[tokio::test]
    async fn a_small_result_is_kept_as_json() {
        let dir = tempdir().unwrap();
        append_entry(dir.path(), &make_entry("task_search")).await;
        let content = tokio::fs::read_to_string(
            dir.path()
                .join(TRAJECTORIES_SUBDIR)
                .join("0194ed5b-f38a-71a7-93fe-7d246f201bae.jsonl"),
        )
        .await
        .unwrap();
        let parsed: Value = serde_json::from_str(content.trim()).unwrap();
        assert_eq!(parsed["result"]["content"][0]["text"], "ok");
    }

    #[tokio::test]
    async fn prune_older_than_removes_only_stale_jsonl_files() {
        let dir = tempdir().unwrap();
        let t = dir.path().join(TRAJECTORIES_SUBDIR);
        tokio::fs::create_dir_all(&t).await.unwrap();
        let old = t.join("0194ed5b-f38a-71a7-93fe-7d246f200001.jsonl");
        let fresh = t.join("0194ed5b-f38a-71a7-93fe-7d246f200002.jsonl");
        let other = t.join("notes.txt");
        for f in [&old, &fresh, &other] {
            tokio::fs::write(f, "x").await.unwrap();
        }
        let day = std::time::Duration::from_secs(86_400);
        let aged = std::time::SystemTime::now() - day * 100;
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(aged)
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(aged)
            .unwrap();

        prune_older_than(dir.path(), day * 90).await;

        assert!(!old.exists());
        assert!(fresh.exists());
        assert!(other.exists(), "only .jsonl files are ours to delete");
    }

    #[tokio::test]
    async fn append_adds_second_line() {
        let dir = tempdir().unwrap();
        append_entry(dir.path(), &make_entry("task_search")).await;
        append_entry(dir.path(), &make_entry("task_search")).await;
        let content = tokio::fs::read_to_string(
            dir.path()
                .join(TRAJECTORIES_SUBDIR)
                .join("0194ed5b-f38a-71a7-93fe-7d246f201bae.jsonl"),
        )
        .await
        .unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        let _: Value = serde_json::from_str(lines[0]).unwrap();
        let _: Value = serde_json::from_str(lines[1]).unwrap();
    }

    // `write_all` completing is not proof the data is durable — only
    // `flush` is. This writer distinguishes the two so the test can assert
    // on the property that actually matters, deterministically, instead of
    // racing real OS thread scheduling (which is what made the original
    // regression only reproduce under full-suite load).
    struct MockWriter {
        flushed: std::sync::Arc<std::sync::atomic::AtomicBool>,
        flush_error: Option<&'static str>,
    }

    impl AsyncWrite for MockWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            src: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Ok(src.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.flushed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            match self.flush_error {
                Some(msg) => std::task::Poll::Ready(Err(std::io::Error::other(msg))),
                None => std::task::Poll::Ready(Ok(())),
            }
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn write_and_flush_flushes_before_returning() {
        let flushed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = MockWriter {
            flushed: flushed.clone(),
            flush_error: None,
        };
        write_and_flush(writer, b"{}\n").await.unwrap();
        assert!(
            flushed.load(std::sync::atomic::Ordering::SeqCst),
            "append_entry must flush before returning, or a buffered write can be lost \
             when the file is dropped and reopened elsewhere"
        );
    }

    #[tokio::test]
    async fn write_and_flush_propagates_flush_error_even_though_write_succeeded() {
        let writer = MockWriter {
            flushed: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            flush_error: Some("flush failed"),
        };
        let err = write_and_flush(writer, b"{}\n").await.unwrap_err();
        assert_eq!(err.to_string(), "flush failed");
    }

    #[tokio::test]
    async fn append_auto_creates_trajectories_dir() {
        let dir = tempdir().unwrap();
        let entry = TrajectoryEntry {
            task_id: crate::models::TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            ..make_entry("task_search")
        };
        append_entry(dir.path(), &entry).await;
        assert!(dir
            .path()
            .join(TRAJECTORIES_SUBDIR)
            .join("0194ed5b-f38a-71a7-93fe-7d246f200007.jsonl")
            .exists());
    }

    #[tokio::test]
    async fn different_tasks_get_separate_files() {
        let dir = tempdir().unwrap();
        let e1 = TrajectoryEntry {
            task_id: crate::models::TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
            ..make_entry("task_search")
        };
        let e2 = TrajectoryEntry {
            task_id: crate::models::TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200002),
            ..make_entry("task_search")
        };
        append_entry(dir.path(), &e1).await;
        append_entry(dir.path(), &e2).await;
        assert!(dir
            .path()
            .join(TRAJECTORIES_SUBDIR)
            .join("0194ed5b-f38a-71a7-93fe-7d246f200001.jsonl")
            .exists());
        assert!(dir
            .path()
            .join(TRAJECTORIES_SUBDIR)
            .join("0194ed5b-f38a-71a7-93fe-7d246f200002.jsonl")
            .exists());
    }

    #[tokio::test]
    async fn fields_round_trip_correctly() {
        let dir = tempdir().unwrap();
        let entry = make_entry("task_search");
        let expected_ts = entry.timestamp;
        append_entry(dir.path(), &entry).await;
        let content = tokio::fs::read_to_string(
            dir.path()
                .join(TRAJECTORIES_SUBDIR)
                .join("0194ed5b-f38a-71a7-93fe-7d246f201bae.jsonl"),
        )
        .await
        .unwrap();
        let parsed: Value = serde_json::from_str(content.trim()).unwrap();
        assert_eq!(parsed["schema_version"], SCHEMA_VERSION);
        assert_eq!(parsed["task_id"], "0194ed5b-f38a-71a7-93fe-7d246f201bae");
        assert_eq!(parsed["method"], "task_search");
        assert_eq!(parsed["args"], json!({"task_id": 42}));
        assert_eq!(parsed["duration_ms"], 10);
        let ts_str = parsed["timestamp"].as_str().unwrap();
        let parsed_ts = chrono::DateTime::parse_from_rfc3339(ts_str).unwrap();
        assert_eq!(
            parsed_ts.timestamp_nanos_opt(),
            expected_ts.timestamp_nanos_opt()
        );
    }
}
