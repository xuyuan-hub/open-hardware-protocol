"""One station-wide label pool. Queue names never leave the local driver."""

from . import cups, label_pdf, winprint
from .basic import Refused

BACKENDS = {"cups_label": cups, "windows_label": winprint}


def members(devices, pool):
    return [d for d in devices.values() if d.get("via_pool") == pool and "print" in d["permit"]]


def status(d):
    details = {
        "printer_number": d["printer_number"],
        "paper": {**d["paper"], "source": "workstation_registration"},
        "accepting": False,
        "enabled": "print" in d["permit"],
    }
    try:
        details["evidence"] = BACKENDS[d["driver"]].probe(d)
        details["accepting"] = True
    except Refused as exc:
        details["reason"] = str(exc)
    except (OSError, ImportError):
        details["reason"] = "BACKEND_UNAVAILABLE"
    except Exception:
        details["reason"] = "QUEUE_UNAVAILABLE"
    return details


def select(devices, pool, params):
    matches = [d for d in members(devices, pool) if d["paper"] == params["paper"]]
    for d in matches:
        if status(d)["accepting"]:
            return d
    return None


def result(params, device=None, job=None):
    return {
        "status": "submitted" if job else "queued",
        "pages": len(params["codes"]),
        "printer_number": device["printer_number"] if job else None,
        "queue": device["target_id"] if job else None,
        "spool_job": device["target_id"] + "-" + job if job else None,
        "cups_state": None,
        "physical_output": "unknown",
    }


def render(d, params):
    try:
        return label_pdf.render(params, d.get("layout"))
    except ImportError as exc:
        raise Refused("INSTALL_BENCH_EXTRA") from exc
    except Refused:
        raise
    except Exception as exc:
        raise Refused("RENDER_FAILED") from exc


def submit(d, document, request_id):
    driver = BACKENDS[d["driver"]]
    try:
        driver.probe(d)
    except Exception as exc:
        raise Refused("QUEUE_CHANGED") from exc
    return driver.submit(d, document, request_id)


def refresh(devices, receipt):
    d = devices.get(receipt["actual_device_id"])
    if not d or d["driver"] != "cups_label" or d.get("via_pool") != receipt["target_id"]:
        return
    number = receipt["result"]["spool_job"].rpartition("-")[2]
    try:
        state = cups.job_state(d, number, receipt["request_id"])
    except Exception:
        return
    if state:
        receipt["result"]["cups_state"] = state
