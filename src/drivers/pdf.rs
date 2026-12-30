//! Vector QR codes and literal text on physical-sized pages. Units are mm except type size.
use anyhow::{Result, bail, ensure};
use flate2::{Compression, write::ZlibEncoder};
use qrcode::{Color, EcLevel, QrCode};
use serde_json::Value;
use std::{collections::HashMap, fmt::Write as _, io::Write};

const PT: f64 = 72.0 / 25.4;
fn drawing(code: &str, w: f64, h: f64, l: &Value) -> Result<Vec<u8>> {
    ensure!(
        !code.trim().is_empty() && code.bytes().all(|b| (32..=126).contains(&b)),
        "INVALID_LABEL"
    );
    let angle = l["angle"].as_i64().unwrap_or(if w > h { -90 } else { 0 });
    let rotation = match angle {
        -90 => "0 1 -1 0",
        0 => "1 0 0 1",
        90 => "0 -1 1 0",
        180 => "-1 0 0 -1",
        _ => bail!("INVALID_ANGLE"),
    };
    let x = l["x"].as_f64().unwrap_or(0.);
    let y = l["y"].as_f64().unwrap_or(0.);
    let (mut cross, mut length) = (w - 2. * x.abs(), h - 2. * y.abs());
    if angle.abs() == 90 {
        std::mem::swap(&mut cross, &mut length);
    }
    let font = l["font_pt"]
        .as_f64()
        .unwrap_or(((cross - 1.) * PT / (code.len() as f64 * 0.6)).clamp(5., 8.5));
    let advance = 0.6 * font / PT;
    let step = 1.15 * font / PT;
    let per_line = ((cross - 1.) / advance).floor() as usize;
    ensure!(per_line > 0, "LAYOUT_INVALID");
    let lines = code.as_bytes().chunks(per_line);
    let qr = QrCode::with_error_correction_level(code.as_bytes(), EcLevel::M)?;
    let n = qr.width();
    let side = l["qr"]
        .as_f64()
        .unwrap_or((cross - 1.).min(length - lines.len() as f64 * step - 1.4));
    let dot = side / (n + 8) as f64;
    let gap = l["gap"].as_f64().unwrap_or(4. * dot + 0.4) - 4. * dot;
    let total = side + gap + lines.len() as f64 * step;
    ensure!(
        side <= cross && total <= length && dot >= 0.18 && gap >= 0.,
        "LAYOUT_INVALID"
    );
    let mut buf = format!(
        "q\n{rotation} {:.6} {:.6} cm\n0 g\n",
        (w / 2. + x) * PT,
        (h / 2. - y) * PT
    );
    let top = total / 2.;
    for r in 0..n {
        let mut col = 0;
        while col < n {
            if qr[(col, r)] == Color::Light {
                col += 1;
                continue;
            }
            let left = col;
            while col < n && qr[(col, r)] == Color::Dark {
                col += 1;
            }
            writeln!(
                buf,
                "{:.6} {:.6} {:.6} {:.6} re",
                ((left + 4) as f64 * dot - side / 2.) * PT,
                (top - (r + 5) as f64 * dot) * PT,
                (col - left) as f64 * dot * PT,
                dot * PT
            )?;
        }
    }
    writeln!(buf, "f\nBT /F1 {font:.6} Tf")?;
    for (i, line) in lines.enumerate() {
        let left = -(line.len() as f64) * advance / 2.;
        let base = top - side - gap - (i as f64 + 0.74) * step;
        write!(buf, "1 0 0 1 {:.6} {:.6} Tm <", left * PT, base * PT)?;
        for b in line {
            write!(buf, "{b:02x}")?;
        }
        buf.push_str("> Tj\n");
    }
    buf.push_str("ET\nQ");
    let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
    zip.write_all(buf.as_bytes())?;
    Ok(zip.finish()?)
}

pub fn render(p: &Value, defaults: &Value) -> Result<Vec<u8>> {
    let w = p["paper"]["width_mm"]
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("INVALID_PAPER"))?;
    let h = p["paper"]["feed_mm"]
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("INVALID_PAPER"))?;
    let layout = p.get("layout").unwrap_or(defaults);
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        vec![],
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier-Bold >>".to_vec(),
    ];
    let mut cache = HashMap::new();
    let mut pages = vec![];
    let mut total = 0;
    for code in p["codes"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("INVALID_LABEL"))?
    {
        let code = code
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("INVALID_LABEL"))?;
        if !cache.contains_key(code) {
            let stream = drawing(code, w, h, layout)?;
            total += stream.len();
            ensure!(total <= 24 * 1024 * 1024, "DOCUMENT_TOO_LARGE");
            let mut data = format!(
                "<< /Length {} /Filter /FlateDecode >>\nstream\n",
                stream.len()
            )
            .into_bytes();
            data.extend(stream);
            data.extend(b"\nendstream");
            objects.push(data);
            cache.insert(code, objects.len());
        }
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>",
                cache[code]
            )
            .into_bytes(),
        );
        pages.push(format!("{} 0 R", objects.len()));
    }
    objects[1]=format!("<< /Type /Pages /Count {} /Kids [{}] /MediaBox [0 0 {:.6} {:.6}] /Resources << /Font << /F1 3 0 R >> >> >>",pages.len(),pages.join(" "),w*PT,h*PT).into_bytes();
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = String::from("0000000000 65535 f \n");
    let count = objects.len() + 1;
    for (i, obj) in objects.into_iter().enumerate() {
        writeln!(offsets, "{:010} 00000 n ", out.len())?;
        writeln!(out, "{} 0 obj", i + 1)?;
        out.extend(obj);
        out.extend(b"\nendobj\n");
    }
    let start = out.len();
    writeln!(
        out,
        "xref\n0 {count}\n{offsets}trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    )?;
    Ok(out)
}
