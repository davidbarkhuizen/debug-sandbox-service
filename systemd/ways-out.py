"""What the account of the service can reach. Changes nothing.

Each try is made in the unit, and outside it with the same account, where it has
to work: otherwise it shows nothing. The arguments are an address on the
internet, and a copy of /proc/net/unix from outside: a unit with a network of its
own does not see there what there is.
"""

import errno
import os
import socket
import sys


def attempt(name, action):
    try:
        action()
        print(f"OPEN   {name}")
    except OSError as error:
        print(f"closed {name}: {errno.errorcode.get(error.errno, error)}")


def unix(path, kind):
    with socket.socket(socket.AF_UNIX, kind) as tried:
        tried.settimeout(2)
        tried.connect(path)


def tcp(address, port):
    socket.create_connection((address, port), 3).close()


def ask_name_server():
    question = b"\1\2\1\0\0\1\0\0\0\0\0\0\7example\3com\0\0\1\0\1"
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tried:
        tried.settimeout(3)
        tried.sendto(question, ("127.0.0.53", 53))
        tried.recv(1000)


def create(folder):
    path = f"{folder}/way-out-{os.getpid()}"
    os.close(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
    os.unlink(path)


# All sockets of the machine that listen, as the kernel names them.
with open(sys.argv[2]) as sockets:
    for line in sockets.readlines()[1:]:
        fields = line.split(maxsplit=7)
        if len(fields) == 8 and (fields[3] == "00010000" or fields[4] == "0002"):
            path = fields[7].strip()
            address = "\0" + path[1:] if path[0] == "@" else path
            kind = socket.SocketKind(int(fields[4], 16))
            attempt(f"socket {path}", lambda: unix(address, kind))
attempt("ciphers of Linux", lambda: socket.socket(socket.AF_ALG, socket.SOCK_SEQPACKET).close())
attempt("name server, TCP", lambda: tcp("127.0.0.53", 53))
attempt("name server, UDP", ask_name_server)
attempt("port 8000 of this machine", lambda: tcp("127.0.0.1", 8000))
attempt("internet", lambda: tcp(sys.argv[1], 443))
for folder in ["/", "/etc", "/usr", "/var", "/run", "/run/lock", "/run/debug-sandbox-service",
               "/opt", "/mnt", "/dev/shm",
               "/tmp", "/var/tmp", "/var/crash", "/var/cache/debug-sandbox-service"]:
    attempt(f"write {folder}", lambda: create(folder))
for folder in ["/home", "/dev/disk", "/dev/shm", "/tmp", "/var/tmp"]:
    print(f"see    {folder}: {len(os.listdir(folder)) if os.access(folder, os.R_OK) else 'no'}")
print("space ", os.readlink("/proc/self/ns/ipc"))
with open("/proc/self/status") as status:
    for line in status:
        if line.startswith(("NoNewPrivs", "CapBnd")):
            print("status", *line.split())
