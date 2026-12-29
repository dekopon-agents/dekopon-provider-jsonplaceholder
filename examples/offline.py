"""Run one README command through the local broker and a loopback-only fixture."""

import json
import socket
import subprocess
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread
from uuid import uuid4


class Posts(BaseHTTPRequestHandler):
    timeout = 5

    def do_GET(self):
        if self.path != "/fixture/posts/7":
            return self.send_error(404)
        self.reply(200, {"userId": 2, "id": 7, "title": "mock title", "body": "mock body"})

    def do_POST(self):
        if self.path != "/fixture/posts":
            return self.send_error(404)
        size = int(self.headers.get("Content-Length", "0"))
        if not 0 < size <= 8192:
            return self.send_error(400)
        post = json.loads(self.rfile.read(size))
        if post != {"userId": 1, "title": "hello", "body": "first post"}:
            return self.send_error(400)
        self.reply(201, {**post, "id": 101})

    def reply(self, status, post):
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(post).encode())


def run(word, *argv):
    invocation = uuid4().hex
    request = {
        "operation": "run",
        "invocation": invocation,
        "traceParent": f"00-{uuid4().hex}-{uuid4().hex[:16]}-01",
        "attestation": {
            "subjects": ["drn:fauxlack:user:fixture:udemo"],
            "agent": "demo",
            "invocation": invocation,
        },
        "word": word,
        "argv": [{"text": arg} for arg in argv],
        "streams": {"stdin": False},
        "sendsRemaining": 0,
    }
    frame = json.dumps({"apiVersion": "dekopon.dev/broker/v1alpha2", "request": request}).encode()
    # The broker returns the command result on the control socket and writes
    # the component's stdout to the separate socket passed with the frame.
    reader, writer = socket.socketpair()
    with reader, writer, socket.socket(socket.AF_UNIX) as control:
        reader.settimeout(10)
        control.settimeout(10)
        control.connect("broker.sock")
        packet = len(frame).to_bytes(4, "big") + frame
        sent = socket.send_fds(control, [packet], [writer.fileno()])
        control.sendall(packet[sent:])
        writer.close()
        with control.makefile("rb") as stream:
            size = int.from_bytes(stream.read(4), "big")
            response = json.loads(stream.read(size))["response"]
        outcome = response.get("outcome", {})
        if outcome.get("type") == "rendered":
            sys.stdout.write(outcome["stdout"])
            sys.stderr.write(outcome["stderr"])
            return outcome["status"]
        if outcome.get("result", {}).get("outcome") != "Succeeded":
            raise SystemExit(response)
        with reader.makefile("rb") as stdout:
            sys.stdout.buffer.write(stdout.read(65536))
        return 0


if __name__ == "__main__":
    with HTTPServer(("127.0.0.1", 18087), Posts) as fixture:
        Thread(target=fixture.serve_forever, daemon=True).start()
        command = ["dekopon-brokerd", "--config", "broker.yaml"]
        with subprocess.Popen(command, stdout=subprocess.DEVNULL) as broker:
            try:
                for _ in range(500):
                    if broker.poll() is not None:
                        raise SystemExit(f"broker exited with status {broker.returncode}")
                    if Path("broker.sock").is_socket():
                        sys.exit(run(*sys.argv[1:]))
                    time.sleep(0.02)
                raise SystemExit("timed out waiting for broker.sock")
            finally:
                broker.terminate()
