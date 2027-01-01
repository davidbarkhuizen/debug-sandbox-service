"""What ordinary programs in Python do. Each part says when it is done."""

import asyncio
import concurrent.futures
import mmap
import multiprocessing
import multiprocessing.shared_memory
import resource
import socket
import sqlite3
import subprocess
import sys
import threading


def double(number):
    return 2 * number


def fill(name):
    memory = multiprocessing.shared_memory.SharedMemory(name)
    memory.buf[0] = 42
    memory.close()


def threads():
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        assert list(pool.map(double, range(100))) == list(range(0, 200, 2))
    done = threading.Event()
    threading.Timer(0.01, done.set).start()
    assert done.wait(5)


def subprocesses():
    run = subprocess.run(["/bin/sh", "-c", "cat; echo more >&2; exit 3"], input=b"text",
                         capture_output=True, timeout=10)
    assert (run.stdout, run.stderr, run.returncode) == (b"text", b"more\n", 3)
    child = subprocess.Popen([sys.executable, "-I", "-c", "input()"], stdin=subprocess.PIPE)
    child.terminate()
    assert child.wait(10) == -15


def processes(way):
    context = multiprocessing.get_context(way)
    with context.Pool(2) as pool:
        assert pool.map(double, range(10)) == list(range(0, 20, 2))
    queue = context.Queue()
    child = context.Process(target=queue.put, args=("text",))
    child.start()
    assert queue.get(timeout=10) == "text"
    child.join(10)
    assert child.exitcode == 0


def shared_memory():
    memory = multiprocessing.shared_memory.SharedMemory(create=True, size=1_000_000)
    child = multiprocessing.Process(target=fill, args=(memory.name,))
    child.start()
    child.join(10)
    assert memory.buf[0] == 42
    memory.close()
    memory.unlink()


def sockets():
    for family, address in [(socket.AF_INET, ("127.0.0.1", 0)), (socket.AF_UNIX, "/tmp/socket")]:
        with socket.socket(family) as listener, socket.socket(family) as client:
            listener.bind(address)
            listener.listen()
            client.connect(listener.getsockname())
            server, _ = listener.accept()
            with server:
                server.sendall(b"hello")
                assert client.recv(10) == b"hello"
    assert socket.getaddrinfo("127.0.0.1", 80)
    one, other = socket.socketpair()
    one.close()
    other.close()


async def many_at_once():
    child = await asyncio.create_subprocess_exec("/bin/echo", "text", stdout=subprocess.PIPE)
    output, _ = await child.communicate()
    await asyncio.gather(*(asyncio.sleep(0.01) for _ in range(100)))
    assert output == b"text\n" and child.returncode == 0


def database():
    with sqlite3.connect("/tmp/database") as database:
        database.execute("pragma journal_mode = wal")
        database.execute("create table numbers (number)")
        database.executemany("insert into numbers values (?)", ((n,) for n in range(1000)))
    assert sqlite3.connect("/tmp/database").execute(
        "select sum(number) from numbers").fetchone() == (499500,)


def memory_maps():
    # 4 GB, of which hardly any is used: that takes no memory.
    with mmap.mmap(-1, 4 << 30) as large:
        large[0] = large[-1] = 1
        assert large[0] + large[-1] == 2
    with open("/tmp/file", "w+b") as file:
        file.truncate(1_000_000)
        with mmap.mmap(file.fileno(), 0) as content:
            content[999_999] = 7


def core_limit():
    # Many programs turn this off for themselves, and have to live with a no.
    assert resource.getrlimit(resource.RLIMIT_CORE) == (1, 1)
    try:
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    except (ValueError, OSError):
        return
    raise AssertionError("it was changed")


if __name__ == "__main__":
    for name, part in [
        ("threads", threads),
        ("subprocess", subprocesses),
        ("processes by fork", lambda: processes("fork")),
        ("processes by spawn", lambda: processes("spawn")),
        ("processes by forkserver", lambda: processes("forkserver")),
        ("shared memory", shared_memory),
        ("sockets", sockets),
        ("asyncio", lambda: asyncio.run(many_at_once())),
        ("sqlite3", database),
        ("memory maps", memory_maps),
        ("core limit", core_limit),
    ]:
        part()
        print(name, flush=True)
