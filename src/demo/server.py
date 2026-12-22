import socket, threading
def talk(conn):
    for line in conn.makefile():
        conn.sendall(line.encode())
listener = socket.create_server(("0.0.0.0", 9000))
while True:
    conn, _ = listener.accept()
    threading.Thread(target=talk, args=(conn,), daemon=True).start()
