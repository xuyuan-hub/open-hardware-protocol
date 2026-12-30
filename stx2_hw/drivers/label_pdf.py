"""One vector QR + its literal code per label. All dimensions except type size are in mm."""

import math
from zlib import compress

from .basic import Refused

PT = 72 / 25.4
ROTATION = {-90: "0 1 -1 0", 0: "1 0 0 1", 90: "0 -1 1 0", 180: "-1 0 0 -1"}


def drawing(code, paper, layout):
    import zxingcpp

    if not code.isascii() or not code.isprintable() or not code.strip():
        raise Refused("INVALID_LABEL")
    width = paper["width_mm"]
    height = paper["feed_mm"]
    angle = layout.get("angle", -90 if width > height else 0)
    x, y = layout.get("x", 0), layout.get("y", 0)
    w, h = width - 2 * abs(x), height - 2 * abs(y)
    cross, length = (h, w) if abs(angle) == 90 else (w, h)
    font = layout.get("font_pt", min(8.5, max(5, (cross - 1) * PT / (len(code) * 0.6))))
    advance = 0.6 * font / PT
    step = 1.15 * font / PT
    per_line = math.floor((cross - 1) / advance)
    if per_line <= 0:
        raise Refused("LAYOUT_INVALID")
    lines = [code[i : i + per_line] for i in range(0, len(code), per_line)]
    symbol = zxingcpp.create_barcode(code, zxingcpp.BarcodeFormat.QRCode, ec_level="M")
    qr = memoryview(zxingcpp.write_barcode_to_image(symbol, add_quiet_zones=True))
    modules = qr.shape[0]
    side = layout.get("qr", min(cross - 1, length - len(lines) * step - 1.4))
    dot = side / modules
    # The API measures the gap from the dark QR edge, including the white border.
    gap = layout.get("gap", 4 * dot + 0.4) - 4 * dot
    total = side + gap + len(lines) * step
    if side > cross or total > length or dot < 0.18 or gap < 0:
        raise Refused("LAYOUT_INVALID")
    commands = ["q", f"{ROTATION[angle]} {(width / 2 + x) * PT:.6f} {(height / 2 - y) * PT:.6f} cm", "0 g"]
    top = total / 2
    pixels = qr.tobytes()
    for row in range(modules):
        strip = pixels[row * modules : (row + 1) * modules]
        col = 0
        while col < modules:
            if strip[col]:
                col += 1
                continue
            start = col
            while col < modules and not strip[col]:
                col += 1
            commands.append(
                f"{(start * dot - side / 2) * PT:.6f} {(top - (row + 1) * dot) * PT:.6f} "
                f"{(col - start) * dot * PT:.6f} {dot * PT:.6f} re"
            )
    commands.extend(("f", f"BT /F1 {font:.6f} Tf"))
    for i, line in enumerate(lines):
        left = -len(line) * advance / 2
        baseline = top - side - gap - (i + 0.74) * step
        commands.append(f"1 0 0 1 {left * PT:.6f} {baseline * PT:.6f} Tm <{line.encode('ascii').hex()}> Tj")
    commands.extend(("ET", "Q"))
    return "\n".join(commands).encode("ascii")


def render(params, defaults=None):
    paper = params["paper"]
    layout = params.get("layout", defaults or {})
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier-Bold >>",
    ]
    cache = {}
    pages = []
    total = 0
    for code in params["codes"]:
        if code not in cache:
            content = compress(drawing(code, paper, layout))
            total += len(content)
            if total > 24 * 1024 * 1024:
                raise Refused("DOCUMENT_TOO_LARGE")
            objects.append(
                f"<< /Length {len(content)} /Filter /FlateDecode >>\nstream\n".encode()
                + content
                + b"\nendstream"
            )
            cache[code] = len(objects)
        objects.append(f"<< /Type /Page /Parent 2 0 R /Contents {cache[code]} 0 R >>".encode())
        pages.append(f"{len(objects)} 0 R")
    width, height = paper["width_mm"] * PT, paper["feed_mm"] * PT
    objects[1] = (
        f"<< /Type /Pages /Count {len(pages)} /Kids [{' '.join(pages)}] "
        f"/MediaBox [0 0 {width:.6f} {height:.6f}] /Resources << /Font << /F1 3 0 R >> >> >>"
    ).encode()
    output = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = ["0000000000 65535 f \n"]
    for index, content in enumerate(objects, 1):
        offsets.append(f"{len(output):010d} 00000 n \n")
        output.extend(f"{index} 0 obj\n".encode() + content + b"\nendobj\n")
    start = len(output)
    output.extend(
        (
            f"xref\n0 {len(offsets)}\n{''.join(offsets)}trailer\n"
            f"<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        ).encode()
    )
    return bytes(output)
