"""One-shot V4L2 / DirectShow capture in a disposable, time-bounded process."""

import re
import sys
import time


def main():
    backend, value, width, height = sys.argv[1:]
    if backend == "v4l2" and re.fullmatch("/dev/video[0-9]+", value):
        device = value
    elif backend == "dshow" and re.fullmatch("[0-9]{1,3}", value):
        device = int(value)
    else:
        raise SystemExit(2)
    import cv2

    cam = cv2.VideoCapture(device, cv2.CAP_V4L2 if backend == "v4l2" else cv2.CAP_DSHOW)
    try:
        if not cam.isOpened():
            raise SystemExit(3)
        cam.set(cv2.CAP_PROP_FRAME_WIDTH, int(width))
        cam.set(cv2.CAP_PROP_FRAME_HEIGHT, int(height))
        cam.set(cv2.CAP_PROP_AUTO_EXPOSURE, 3 if backend == "v4l2" else 0.75)
        started = time.monotonic()
        while True:
            ok, frame = cam.read()
            if not ok:
                raise SystemExit(4)
            if time.monotonic() - started >= 0.7:
                break
        if frame.shape[:2] != (int(height), int(width)):
            raise SystemExit(5)
        ok, encoded = cv2.imencode(".png", frame)
        if not ok:
            raise SystemExit(4)
        sys.stdout.buffer.write(encoded.tobytes())
    finally:
        cam.release()


if __name__ == "__main__":
    main()
