use kova_protocol::rpc::IpcFrame;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::IpcError;

/// Maximum single NDJSON frame size (16 MiB) to guard against unbounded allocation.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Reads a single NDJSON-encoded `IpcFrame`. Returns `Ok(None)` on clean EOF.
pub async fn read_frame<R>(reader: &mut R) -> Result<Option<IpcFrame>, IpcError>
where
    R: AsyncBufRead + Unpin,
{
    let mut buf = Vec::new();
    let n = read_line_bounded(reader, &mut buf, MAX_FRAME_BYTES).await?;
    if n == 0 {
        return Ok(None);
    }

    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    if buf.is_empty() {
        return Ok(None);
    }

    let frame = serde_json::from_slice::<IpcFrame>(&buf)
        .map_err(|err| IpcError::Protocol(format!("invalid IPC frame JSON: {err}")))?;
    Ok(Some(frame))
}

/// Writes a single `IpcFrame` terminated by `\n` and flushes.
pub async fn write_frame<W>(writer: &mut W, frame: &IpcFrame) -> Result<(), IpcError>
where
    W: AsyncWrite + Unpin,
{
    let mut bytes = serde_json::to_vec(frame)
        .map_err(|err| IpcError::Protocol(format!("failed to encode IPC frame: {err}")))?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol(format!(
            "IPC frame size {} exceeds limit {}",
            bytes.len(),
            MAX_FRAME_BYTES
        )));
    }
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

async fn read_line_bounded<R>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<usize, IpcError>
where
    R: AsyncBufRead + Unpin,
{
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(total);
        }

        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total + take > max_bytes {
                return Err(IpcError::Protocol(format!(
                    "IPC frame exceeded max size {max_bytes} bytes"
                )));
            }
            out.extend_from_slice(&available[..take]);
            reader.consume(take);
            total += take;
            return Ok(total);
        }

        let len = available.len();
        if total + len > max_bytes {
            return Err(IpcError::Protocol(format!(
                "IPC frame exceeded max size {max_bytes} bytes"
            )));
        }
        out.extend_from_slice(available);
        reader.consume(len);
        total += len;
    }
}
