import json, socket, sys, threading, time
for _ in range(40):
    try:
        sock = socket.create_connection((sys.argv[1], 9000), timeout=5)
        break
    except OSError:
        time.sleep(0.25)
sock.settimeout(None)
sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
for option, value in ((socket.TCP_KEEPIDLE, 3), (socket.TCP_KEEPINTVL, 3), (socket.TCP_KEEPCNT, 3)):
    sock.setsockopt(socket.IPPROTO_TCP, option, value)
def say(**what):
    print(json.dumps(what), flush=True)
def hear():
    try:
        for line in sock.makefile():
            say(kind="reply", id=int(line))
        say(kind="end", why="closed")
    except OSError as error:
        say(kind="end", why=error.strerror)
threading.Thread(target=hear, daemon=True).start()
say(kind="open")
for line in sys.stdin:
    try:
        sock.sendall(line.encode())
    except OSError:
        pass
