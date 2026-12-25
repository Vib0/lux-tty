"""Makes servers on this computer as far away as real ones: far.py <delay in ms> <listen> <to> ...

Everything that passes waits that long in each direction. Nothing is held back beyond that, as on a fast line.
"""

import asyncio
import sys

DELAY = float(sys.argv[1]) / 1000


async def pass_on(reader, writer):
    loop = asyncio.get_running_loop()
    waiting = asyncio.Queue()

    async def take():
        while data := await reader.read(65536):
            waiting.put_nowait((loop.time() + DELAY, data))
        waiting.put_nowait((loop.time() + DELAY, b""))

    task = asyncio.create_task(take())
    try:
        while True:
            at, data = await waiting.get()
            await asyncio.sleep(at - loop.time())
            if not data:
                break
            writer.write(data)
            await writer.drain()
    finally:
        task.cancel()
        writer.close()


async def main():
    def way(to):
        async def connect(reader, writer):
            far_reader, far_writer = await asyncio.open_connection(to, 22)
            both = pass_on(reader, far_writer), pass_on(far_reader, writer)
            await asyncio.gather(*both, return_exceptions=True)

        return connect

    pairs = zip(sys.argv[2::2], sys.argv[3::2])
    servers = [await asyncio.start_server(way(to), listen, 22) for listen, to in pairs]
    await asyncio.gather(*(s.serve_forever() for s in servers))


asyncio.run(main())
