"""Windows GDI driver using the same page layout, rasterized before StartDoc."""

import tempfile
from contextlib import contextmanager
from pathlib import Path

import json
import os
import sys


class Refused(Exception):
    pass


def env(config, name):
    return os.environ[config[name]]



@contextmanager
def printer(d):
    import win32print

    q = env(d, "queue_env")
    handle = win32print.OpenPrinter(q)
    try:
        yield handle
    finally:
        win32print.ClosePrinter(handle)


@contextmanager
def context(d):
    import win32con as k
    import win32gui
    import win32print

    handle = win32gui.CreateDC("WINSPOOL", env(d, "queue_env"), None)
    try:
        width, height, dx, dy, ox, oy = (
            win32print.GetDeviceCaps(handle, i)
            for i in (
                k.PHYSICALWIDTH,
                k.PHYSICALHEIGHT,
                k.LOGPIXELSX,
                k.LOGPIXELSY,
                k.PHYSICALOFFSETX,
                k.PHYSICALOFFSETY,
            )
        )
        paper = d["paper"]
        if (
            dx <= 0
            or dy <= 0
            or abs(width * 25.4 / dx - paper["width_mm"]) > 0.6
            or abs(height * 25.4 / dy - paper["feed_mm"]) > 0.6
        ):
            raise Refused("DRIVER_PAPER_MISMATCH")
        yield handle, (-ox, -oy, width - ox, height - oy), dx, dy
    finally:
        win32gui.DeleteDC(handle)


def probe(d):
    import win32print as spool

    with printer(d) as h:
        info = spool.GetPrinter(h, 2)
        if info["Status"] & (0x1 | 0x2 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x1000 | 0x100000 | 0x400000):
            raise Refused("QUEUE_NOT_READY")
        mode = info.get("pDevMode")
        if mode and mode.Copies > 1:
            raise Refused("DRIVER_MULTIPLE_COPIES")
    with context(d):
        return "windows_queue"


def submit(d, document, rid):
    import pypdfium2 as pdfium
    import win32print as spool
    from PIL import Image, ImageWin

    with context(d) as (dc, rect, dx, dy), tempfile.TemporaryDirectory() as folder:
        paths = []
        try:
            pdf = pdfium.PdfDocument(document)
            try:
                for i in range(len(pdf)):
                    page = pdf[i]
                    bitmap = page.render(scale=max(dx, dy) / 72, grayscale=True)
                    path = Path(folder) / f"{i}.png"
                    bitmap.to_pil().save(path)
                    paths.append(path)
                    bitmap.close()
                    page.close()
            finally:
                pdf.close()
        except Exception as exc:
            raise Refused("RENDER_FAILED") from exc
        job = spool.StartDoc(dc, (f"Open Hardware Protocol {rid}", None, None, 0))
        if job <= 0:
            raise RuntimeError("MISSING_SPOOL_RECEIPT")
        try:
            for path in paths:
                spool.StartPage(dc)
                with Image.open(path) as image:
                    ImageWin.Dib(image).draw(dc, rect)
                spool.EndPage(dc)
            spool.EndDoc(dc)
        except Exception:
            spool.AbortDoc(dc)
            raise
        return str(job)


if __name__ == "__main__":
    config = json.loads(sys.stdin.buffer.readline())
    proof = probe(config)
    if len(sys.argv) == 1:
        print(proof)
    else:
        print(submit(config, sys.stdin.buffer.read(), sys.argv[1]))
