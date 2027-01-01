use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const SUPPORTED_MCP_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05", "2024-10-07"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramingMode {
    NewlineJson,
    ContentLength,
}

#[derive(Debug, Deserialize)]
pub struct JsonRpcIncoming {
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub method: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested {
        for &ver in SUPPORTED_MCP_VERSIONS {
            if ver == req {
                return ver;
            }
        }
    }
    DEFAULT_MCP_PROTOCOL_VERSION
}

pub fn tool_success(payload: &impl Serialize) -> Value {
    let pretty = serde_json::to_string_pretty(payload).unwrap_or_else(|_| "{}".to_string());
    let structured = serde_json::to_value(payload).unwrap_or(Value::Null);
    json!({
        "content": [
            {
                "type": "text",
                "text": pretty
            }
        ],
        "structuredContent": structured,
        "isError": false
    })
}

pub fn tool_error(message: impl Into<String>) -> Value {
    let msg = message.into();
    json!({
        "content": [
            {
                "type": "text",
                "text": msg
            }
        ],
        "isError": true
    })
}

/// Reads the next JSON-RPC payload from `reader`, supporting both standard MCP
/// newline-delimited JSON and `Content-Length:` framed JSON-RPC messages.
pub fn read_next_message<R: BufRead>(
    reader: &mut R,
) -> Result<Option<(String, FramingMode)>, String> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed reading stdin: {e}"))?;
        if bytes_read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Ok(Some((trimmed.to_string(), FramingMode::NewlineJson)));
        }

        // Parse HTTP-style headers (`Content-Length: N`)
        let mut content_length = parse_content_length_header(trimmed);
        loop {
            let mut header_line = String::new();
            let header_bytes = reader
                .read_line(&mut header_line)
                .map_err(|e| format!("Failed reading header line: {e}"))?;
            if header_bytes == 0 {
                return Err("Unexpected EOF inside message headers.".to_string());
            }
            let h_trim = header_line.trim();
            if h_trim.is_empty() {
                break;
            }
            if content_length.is_none() {
                content_length = parse_content_length_header(h_trim);
            }
        }
        let len =
            content_length.ok_or_else(|| format!("Unrecognized non-JSON frame line: {trimmed}"))?;
        if len > 32 * 1024 * 1024 {
            return Err(format!("JSON-RPC payload too large ({len} bytes)."));
        }
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .map_err(|e| format!("Failed reading {len}-byte payload: {e}"))?;
        let payload =
            String::from_utf8(buf).map_err(|e| format!("Invalid UTF-8 JSON-RPC payload: {e}"))?;
        return Ok(Some((payload, FramingMode::ContentLength)));
    }
}

fn parse_content_length_header(line: &str) -> Option<usize> {
    let (name, value) = line.split_once(':')?;
    if name.trim().eq_ignore_ascii_case("Content-Length") {
        value.trim().parse::<usize>().ok()
    } else {
        None
    }
}

pub fn write_response<W: Write>(
    writer: &mut W,
    response: &JsonRpcResponse,
    framing: FramingMode,
) -> Result<(), String> {
    let serialized = serde_json::to_string(response)
        .map_err(|e| format!("Failed serializing JSON-RPC response: {e}"))?;
    match framing {
        FramingMode::NewlineJson => {
            writer
                .write_all(serialized.as_bytes())
                .and_then(|_| writer.write_all(b"\n"))
                .and_then(|_| writer.flush())
                .map_err(|e| format!("Failed writing to stdout: {e}"))?;
        }
        FramingMode::ContentLength => {
            let header = format!("Content-Length: {}\r\n\r\n", serialized.len());
            writer
                .write_all(header.as_bytes())
                .and_then(|_| writer.write_all(serialized.as_bytes()))
                .and_then(|_| writer.flush())
                .map_err(|e| format!("Failed writing framed response to stdout: {e}"))?;
        }
    }
    Ok(())
}
