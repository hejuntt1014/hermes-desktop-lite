use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

// Leave room in device.exec's 1 MiB tail buffer for the enclosing shell's output.
const INLINE_BUDGET: usize = 768 * 1024;

pub(crate) fn forward(request: &str) -> Result<()> {
    let mut bytes = Vec::new();
    let mut input = io::stdin().lock();
    let mut block = [0u8; 32 * 1024];
    let mut out = io::stdout().lock();
    // A call returns one JSON object. Descendants of the driver can inherit
    // stdout and keep it open after the complete response has arrived.
    let mut result = loop {
        let n = input.read(&mut block)?;
        if n == 0 {
            out.write_all(&bytes)?;
            return Ok(());
        }
        bytes.extend_from_slice(&block[..n]);
        if block[..n].iter().rev().find(|b| !b.is_ascii_whitespace()) == Some(&b'}')
            && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        {
            break value;
        }
    };
    let Some(returned) = result["screenshot_file_path"].as_str() else {
        out.write_all(&bytes)?;
        return Ok(());
    };
    let normalized = returned.replace('\\', "/");
    let normalized = if let Some(rest) = normalized.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else {
        normalized.trim_start_matches("//?/").to_owned()
    };
    let requested = serde_json::from_str::<Value>(request)
        .ok()
        .and_then(|v| v["screenshot_out_file"].as_str().map(PathBuf::from));
    let path = Path::new(&normalized);
    result["screenshot_file_path"] = Value::String(normalized.clone());
    // Only consume the gateway's own single-use screenshot in the local temp directory.
    // Custom destinations and oversized captures keep the upstream chunked file transport.
    let temporary = requested.as_deref() == Some(path)
        && path.parent() == Some(std::env::temp_dir().as_path())
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("hermes-cua-shot-"))
            .and_then(|n| n.strip_suffix(".png"))
            .is_some_and(|n| n.len() == 12 && n.bytes().all(|c| c.is_ascii_hexdigit()));
    let mut inlined = false;
    if temporary
        && let Ok(meta) = fs::symlink_metadata(path)
        && meta.is_file()
        && meta.len() < INLINE_BUDGET as u64
        && bytes.len() + meta.len() as usize * 4 / 3 + 64 < INLINE_BUDGET
        && let Ok(png) = fs::read(path)
        && png.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        result["screenshot_png_b64"] = Value::String(STANDARD.encode(png));
        inlined = true;
    }
    serde_json::to_writer(&mut out, &result)?;
    out.write_all(b"\n")?;
    out.flush()?;
    if inlined {
        let _ = fs::remove_file(path);
    }
    Ok(())
}
