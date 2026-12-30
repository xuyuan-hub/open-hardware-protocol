use crate::{binding, local, now, text};
use anyhow::{Result, bail, ensure};
use image::{DynamicImage, ImageFormat};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn source(d: &Value) -> Result<String> {
    let id = binding(d, "camera_env")?;
    match d["backend"].as_str() {
        Some("avfoundation") if cfg!(target_os = "macos") => Ok(id),
        Some("v4l2") if cfg!(target_os = "linux") => {
            let p = std::fs::canonicalize(id)?.to_string_lossy().into_owned();
            ensure!(
                regex::Regex::new("^/dev/video[0-9]+$")?.is_match(&p),
                "CAMERA_NOT_BOUND"
            );
            Ok(p)
        }
        Some("dshow")
            if cfg!(windows) && id.len() <= 3 && id.bytes().all(|c| c.is_ascii_digit()) =>
        {
            Ok(id)
        }
        _ => bail!("CAMERA_NOT_BOUND"),
    }
}
pub fn probe(d: &Value) -> Result<Value> {
    let id = source(d)?;
    let mut result = json!({"backend":d["backend"],"frame_verified":false});
    if d["backend"] == "avfoundation" {
        let devices = local::list_cameras()?;
        let cam = devices["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"] == id)
            .ok_or_else(|| anyhow::anyhow!("CAMERA_NOT_BOUND"))?;
        ensure!(devices["permission"] == 3, "CAMERA_PERMISSION_REQUIRED");
        let names: Vec<_> = d["presets"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, s)| {
                cam["sizes"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!([s["width_px"], s["height_px"]])))
            })
            .map(|(k, _)| k)
            .collect();
        ensure!(!names.is_empty(), "PRESET_UNAVAILABLE");
        result["available_presets"] = json!(names);
    } else if d["backend"] == "dshow" {
        result["reason"] = "CAPTURE_NOT_VERIFIED".into();
    }
    Ok(result)
}
fn frame(d: &Value, key: &str, limit: Duration) -> Result<DynamicImage> {
    let id = source(d)?;
    let mut cmd = if d["backend"] == "avfoundation" {
        let mut c = Command::new(local::camera_helper()?);
        c.arg("capture");
        c
    } else {
        let mut c = local::python(include_str!("../../native/uvc_worker.py"));
        c.arg(text(d, "backend")?);
        c
    };
    let mode = &d["presets"][key];
    let bytes = local::run(
        cmd.args([
            id,
            mode["width_px"].to_string(),
            mode["height_px"].to_string(),
        ]),
        &[],
        limit,
    )?;
    let image = image::load_from_memory(&bytes)?;
    ensure!(
        mode["width_px"] == image.width() && mode["height_px"] == image.height(),
        "PRESET_UNAVAILABLE"
    );
    ensure!(
        image.to_luma8().as_raw().iter().any(|&p| p >= 24),
        "FRAME_DARK"
    );
    Ok(image)
}
pub fn capture(d: &Value, p: &Value, dir: &Path) -> Result<Value> {
    let image = frame(d, &text(p, "preset")?, Duration::from_secs(35))?;
    let at = now();
    let id = format!("img-{}", uuid::Uuid::new_v4());
    let ext = text(p, "format")?;
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    if ext == "jpeg" {
        image::codecs::jpeg::JpegEncoder::new_with_quality(temp.as_file_mut(), 97)
            .encode_image(&image.to_rgb8())?;
    } else {
        image.write_to(temp.as_file_mut(), ImageFormat::Png)?;
    }
    temp.persist_noclobber(dir.join(format!("{id}.{ext}")))?;
    Ok(
        json!({"artifact_id":id,"mime_type":format!("image/{ext}"),"captured_at":at,"width_px":image.width(),"height_px":image.height()}),
    )
}
fn read_qr(image: &DynamicImage) -> Result<String> {
    let pixels = image.to_luma8();
    let mut decoder = quircs::Quirc::default();
    let mut codes = HashSet::new();
    for grid in decoder
        .identify(image.width() as usize, image.height() as usize, &pixels)
        .flatten()
    {
        if let Ok(data) = grid.decode() {
            let code = String::from_utf8(data.payload)?;
            ensure!(
                !code.chars().any(char::is_control) && (1..=256).contains(&code.chars().count()),
                "INVALID_CODE"
            );
            codes.insert(code);
        }
    }
    ensure!(codes.len() <= 1, "MULTIPLE_CODES");
    codes
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("NO_CODE"))
}
pub fn scan(d: &Value, p: &Value) -> Result<Value> {
    let start = Instant::now();
    let limit = Duration::from_millis(
        p["timeout_ms"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("INVALID_TIMEOUT"))?,
    );
    let image = frame(d, &text(d, "scan_preset")?, limit)?;
    let code = read_qr(&image)?;
    ensure!(start.elapsed() <= limit, "NO_CODE");
    Ok(json!({"code":code,"observed_at":now()}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_decode() {
        let symbol = qrcode::QrCode::new(b"OHP-TEST1").unwrap();
        let size = symbol.width() as u32;
        let pixels = image::GrayImage::from_fn((size + 8) * 8, (size + 8) * 8, |x, y| {
            let (a, b) = (x / 8, y / 8);
            let dark = (4..size + 4).contains(&a)
                && (4..size + 4).contains(&b)
                && symbol[((a - 4) as usize, (b - 4) as usize)] == qrcode::Color::Dark;
            image::Luma([if dark { 0 } else { 255 }])
        });
        assert_eq!(read_qr(&pixels.into()).unwrap(), "OHP-TEST1");
    }
}
