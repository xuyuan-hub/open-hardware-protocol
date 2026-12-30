"""Launch the offline examples or an explicitly configured local MCP station."""

import argparse
import asyncio
import json
from pathlib import Path

from mcp.server.stdio import stdio_server

from .demo import build_demo
from .server import Gateway
from .station import station


async def serve(server):
    async with stdio_server() as streams:
        await server.run(*streams, server.create_initialization_options())


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--config", type=Path, help="local station file; omitted = simulation")
    p.add_argument("--enable-control", action="store_true", help="enable explicitly permitted operations")
    p.add_argument("--check", action="store_true", help="validate the station offline")
    p.add_argument(
        "--release-held",
        metavar="UUID",
        help="operator reconciliation only; stop all gateway processes first",
    )
    args = p.parse_args()
    if args.config is None:
        if args.enable_control or args.check or args.release_held:
            p.error("specify --config")
        server = build_demo()
    else:
        path = args.config.resolve()
        config = json.loads(path.read_text(encoding="utf-8"))
        if args.check:
            _, targets, _ = station(config)
            print("Valid. No device traffic.", len(targets), "target(s)")
            return
        gateway = Gateway(config, path.with_suffix(".sqlite3"), args.enable_control)
        if args.release_held:
            gateway.journal.release(args.release_held)
            print("Released a local hold only. No device command sent.")
            return
        server = gateway.server()
    asyncio.run(serve(server))


if __name__ == "__main__":
    main()
