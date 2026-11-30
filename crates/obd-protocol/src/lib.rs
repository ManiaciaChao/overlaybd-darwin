//! v1: big-endian u32 byte length followed by UTF-8 JSON; bounded frames.
//!
//! A message larger than [`MAX_FRAME`] travels as a chain of chunks instead of
//! being refused: every chunk header carries [`CONTINUATION`] except the last
//! one. A message that fits one frame is sent exactly as v1 sends it, so peers
//! that predate chunking stay compatible for every payload they could already
//! carry, and a receiver that predates chunking fails only on payloads it
//! already failed on.
use anyhow::{ensure, Result};
use obd_core_adapter::Geometry;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
pub const VERSION: u32 = 1;
/// Largest single frame on the wire.
pub const MAX_FRAME: usize = 1024 * 1024;
/// Largest message reassembled from one or more frames.
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// Header flag marking a chunk that another chunk follows.
const CONTINUATION: u32 = 1 << 31;
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    pub operation: Operation,
}
impl Request {
    pub fn new(operation: Operation) -> Self {
        Self {
            version: VERSION,
            operation,
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    PublishSnapshot {
        id: String,
        repository: String,
        compression: String,
    },
    PullImage {
        id: String,
        manifest: String,
    },
    FetchImage {
        id: String,
    },
    CompactSnapshot {
        source: String,
        name: String,
    },
    SpaceUsage {
        kind: String,
        id: String,
    },
    StorageStats {
        id: String,
        #[serde(default)]
        refresh: bool,
    },
    ForkStatus {
        id: Option<String>,
    },
    ImportImage {
        id: String,
        image_config: std::path::PathBuf,
    },
    ExportSnapshot {
        id: String,
        output: std::path::PathBuf,
        #[serde(default)]
        compression: Option<String>,
    },
    CancelFork {
        id: String,
    },
    DeviceFeatures,
    DeviceMount {
        dev_id: u32,
        mountpoint: std::path::PathBuf,
        volume: Option<String>,
        #[serde(default)]
        nobrowse: bool,
    },
    DeviceUnmount {
        dev_id: u32,
        volume: Option<String>,
    },
    DeviceRuntimeCreate {
        dev_id: u32,
        source_image_config: std::path::PathBuf,
        image: String,
        #[serde(default)]
        read_only: bool,
    },
    ImageFork {
        source: String,
        id: String,
        #[serde(default)]
        live: bool,
    },
    DeviceCreate {
        dev_id: u32,
        image: Option<String>,
        image_config: Option<std::path::PathBuf>,
        global_config: Option<std::path::PathBuf>,
        #[serde(default)]
        read_only: bool,
    },
    DeviceDelete {
        dev_id: u32,
    },
    DeviceStatus {
        dev_id: Option<u32>,
    },
    CreatePacked {id:String,geometry:Geometry,compression:String,dedupe:bool},
    CreateCompressed {
        id: String,
        geometry: Geometry,
        compression: String,
    },
    SetCompression {
        id: String,
        compression: String,
    },
    CompactImage {
        id: String,
    },
    Create {
        id: String,
        geometry: Geometry,
    },
    List,
    Stat {
        id: String,
    },
    Snapshot {
        id: String,
        name: String,
        #[serde(default)]
        seal: bool,
    },
    LiveSnapshot {
        id: String,
        name: String,
    },
    PendingRestacks,
    Snapshots,
    Fork {
        snapshot: String,
        id: String,
    },
    Delete {
        id: String,
    },
    DeleteSnapshot {
        id: String,
    },
    Resource {
        id: String,
    },
    Gc,
    Claim {
        id: String,
        writable: bool,
        instance: String,
    },
    Poll {
        attachment: obd_runtime::Attachment,
        receipt: Option<obd_runtime::Receipt>,
        closed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        storage_report: Option<obd_runtime::storage_stats::StorageReport>,
    },
    Leases,
    Recover {
        token: String,
        confirmed_offline: bool,
    },
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub version: u32,
    pub result: Option<serde_json::Value>,
    pub error: Option<RemoteError>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct RemoteError {
    pub errno: i32,
    pub message: String,
}
impl Response {
    pub fn success(value: serde_json::Value) -> Self {
        Self {
            version: VERSION,
            result: Some(value),
            error: None,
        }
    }
    pub fn failure(errno: i32, message: String) -> Self {
        Self {
            version: VERSION,
            result: None,
            error: Some(RemoteError { errno, message }),
        }
    }
    pub fn into_result(self) -> Result<serde_json::Value> {
        ensure!(self.version == VERSION, "protocol version mismatch");
        if let Some(e) = self.error {
            anyhow::bail!("errno {}: {}", e.errno, e.message);
        }
        self.result
            .ok_or_else(|| anyhow::anyhow!("missing response result"))
    }
}
pub async fn receive<R: AsyncRead + Unpin, T: DeserializeOwned>(stream: &mut R) -> Result<T> {
    let mut data = Vec::new();
    loop {
        let header = stream.read_u32().await?;
        let terminal = header & CONTINUATION == 0;
        let len = (header & !CONTINUATION) as usize;
        ensure!(len > 0 && len <= MAX_FRAME, "invalid frame length");
        ensure!(
            data.len() + len <= MAX_MESSAGE,
            "message exceeds {MAX_MESSAGE} bytes"
        );
        let offset = data.len();
        data.resize(offset + len, 0);
        stream.read_exact(&mut data[offset..]).await?;
        if terminal {
            return Ok(serde_json::from_slice(&data)?);
        }
    }
}
pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(stream: &mut W, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= MAX_MESSAGE,
        "message too large: {} bytes exceeds {MAX_MESSAGE}",
        bytes.len()
    );
    let mut offset = 0;
    loop {
        let end = (offset + MAX_FRAME).min(bytes.len());
        let more = end < bytes.len();
        let header = (end - offset) as u32 | if more { CONTINUATION } else { 0 };
        stream.write_u32(header).await?;
        stream.write_all(&bytes[offset..end]).await?;
        offset = end;
        if !more {
            break;
        }
    }
    stream.flush().await?;
    Ok(())
}
pub async fn call(stream: &mut tokio::net::UnixStream, op: Operation) -> Result<serde_json::Value> {
    send(stream, &Request::new(op)).await?;
    receive::<_, Response>(stream).await?.into_result()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn sends_a_small_message_as_one_v1_frame() {
        let (mut writer, mut reader) = duplex(4096);
        tokio::spawn(async move { send(&mut writer, &"hello").await.unwrap() });
        let header = reader.read_u32().await.unwrap();
        assert_eq!(header & CONTINUATION, 0);
        assert_eq!(header as usize, "\"hello\"".len());
        let mut body = vec![0; header as usize];
        reader.read_exact(&mut body).await.unwrap();
        assert_eq!(body, b"\"hello\"");
    }

    #[tokio::test]
    async fn reassembles_a_message_larger_than_one_frame() {
        let payload = "x".repeat(3 * MAX_FRAME);
        let expected = payload.clone();
        let (mut writer, mut reader) = duplex(MAX_FRAME);
        tokio::spawn(async move { send(&mut writer, &payload).await.unwrap() });
        let decoded: String = receive(&mut reader).await.unwrap();
        assert_eq!(decoded, expected);
    }

    #[tokio::test]
    async fn decodes_a_single_frame_written_by_a_chunking_unaware_peer() {
        let (mut writer, mut reader) = duplex(4096);
        let body = serde_json::to_vec(&"legacy").unwrap();
        tokio::spawn(async move {
            writer.write_u32(body.len() as u32).await.unwrap();
            writer.write_all(&body).await.unwrap();
        });
        let decoded: String = receive(&mut reader).await.unwrap();
        assert_eq!(decoded, "legacy");
    }

    #[tokio::test]
    async fn rejects_a_chunk_larger_than_the_frame_limit() {
        let (mut writer, mut reader) = duplex(64);
        tokio::spawn(async move {
            writer.write_u32((MAX_FRAME + 1) as u32).await.unwrap();
            writer.write_all(&[b' '; 64]).await.unwrap();
        });
        let error = receive::<_, serde_json::Value>(&mut reader)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("invalid frame length"),
            "{error}"
        );
    }
}
