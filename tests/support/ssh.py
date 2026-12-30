#!/usr/bin/env python3
"""Single-host ssh stand-in. The host directory contains an independent profile."""
import asyncio
import os
from pathlib import Path
import sys
import time

root = Path(os.environ["SAAMBHA_TEST_HOST"])
args = sys.argv[1:]
with (root / "calls").open("a") as log:
    print(args, file=log)
if os.environ.get("SAAMBHA_TEST_INITIAL") in args:
    root = Path(os.environ["SAAMBHA_TEST_INITIAL_ROOT"])
    os.environ["SAAMBHA_TEST_DEST"] = os.environ["SAAMBHA_TEST_INITIAL"]
dest = args.index(os.environ["SAAMBHA_TEST_DEST"])
while (root / "offline").exists():
    time.sleep(.05)

async def copy(reader, writer):
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    finally:
        writer.close()

async def forward(reader, writer):
    try:
        remote, upstream = await asyncio.open_connection("127.0.0.1", int(port))
    except OSError:
        writer.close()
        return
    with (root / "traffic").open("a") as log:
        print(os.getpid(), port, file=log)
    await asyncio.gather(copy(reader, upstream), copy(remote, writer))

async def serve():
    server = await asyncio.start_server(forward, "127.0.0.1", int(local))
    with (root / "tunnels").open("a") as log:
        print(os.getpid(), file=log)
    await server.serve_forever()

for i, opt in enumerate(args[:dest]):
    if opt.startswith("-L"):
        *bind, local, host, port = (opt[2:] or args[i+1]).split(":")
        assert bind in ([], ["127.0.0.1"], ["localhost"]) and host in ("localhost","127.0.0.1")
        asyncio.run(serve())

os.chdir(root)
env = dict(os.environ, HOME=str(root), XDG_STATE_HOME=str(root/"state"),
           PATH=str(root)+":"+os.environ["PATH"], SAAMBHA_HARNESS="claude",
           SAAMBHA_PORT=(root/"port").read_text())
for k, v in list(env.items()):
    if k.startswith("SAAMBHA_") and v.startswith(os.environ["HOME"]+"/"):
        env[k] = str(root)+v[len(os.environ["HOME"]):]
for k in ("DISPLAY","WAYLAND_DISPLAY","DBUS_SESSION_BUS_ADDRESS"):
    env.pop(k,None)
os.execve("/bin/sh", ["sh","-c"," ".join(args[dest+1:])], env)
