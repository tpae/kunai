#!/usr/bin/env python3
"""A TCP proxy that holds everything back by a fixed time in each direction,
as if the server were far away.
Usage: slow-proxy.py <listen port> <target port> <ms each way>"""
import asyncio
import sys

LISTEN, TARGET, WAIT = int(sys.argv[1]), int(sys.argv[2]), float(sys.argv[3]) / 1000


async def pump(r, w):
    q = asyncio.Queue()
    now = asyncio.get_running_loop().time

    async def send():
        while (item := await q.get()) is not None:
            await asyncio.sleep(max(0, item[0] - now()))
            w.write(item[1])
            await w.drain()
        w.close()

    t = asyncio.create_task(send())
    try:
        while data := await r.read(1 << 16):
            q.put_nowait((now() + WAIT, data))
    except ConnectionError:
        pass
    q.put_nowait(None)
    try:
        await t
    except ConnectionError:
        pass


async def one(r, w):
    r2, w2 = await asyncio.open_connection("127.0.0.1", TARGET)
    await asyncio.gather(pump(r, w2), pump(r2, w))


async def main():
    async with await asyncio.start_server(one, "127.0.0.1", LISTEN) as s:
        await s.serve_forever()


asyncio.run(main())
