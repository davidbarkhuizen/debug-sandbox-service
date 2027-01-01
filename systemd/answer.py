"""For systemd/test.sh: answers each connection to the socket that it is given."""

import socket

listener = socket.socket(fileno=0)
while True:
    connection, _ = listener.accept()
    connection.recv(1000)
    connection.sendall(b"HTTP/1.0 200 OK\r\n\r\nhello\n")
    connection.close()
