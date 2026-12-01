#!/usr/bin/env python3
"""A stand-in for `qwen --acp` that streams text at a fixed rate (200 deltas per second).

Usage: stream-stub.py <fixture.jsonl> <seconds>. The first two results of the recorded fixture
answer `initialize` and `session/new`; a `session/prompt` is answered with `seconds * 200`
text chunks, paced on an absolute schedule, then an end-of-turn. Any other request gets an empty
result. It reads stdin and writes stdout only.
"""
import json
import sys
import time

RATE = 200


def main() -> None:
    fixture, seconds = sys.argv[1], float(sys.argv[2])
    with open(fixture, encoding="utf-8") as f:
        recorded = [json.loads(line) for line in f if line.strip()]
    results = {"initialize": recorded[0]["result"], "session/new": recorded[1]["result"]}
    session = results["session/new"]["sessionId"]

    def send(obj: dict) -> None:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

    for line in sys.stdin:
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        method, ident = msg.get("method"), msg.get("id")
        if method is None or ident is None:
            continue
        if method != "session/prompt":
            send({"jsonrpc": "2.0", "id": ident, "result": results.get(method, {})})
            continue
        if "HEARTH_BENCH" in line:  # the probe reporting a result: answer at once
            send({"jsonrpc": "2.0", "id": ident, "result": {"stopReason": "end_turn"}})
            continue
        start = time.monotonic()
        for i in range(int(seconds * RATE)):
            delay = start + i / RATE - time.monotonic()
            if delay > 0:
                time.sleep(delay)
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"tok{i:08d} "},
                    },
                },
            })
        send({"jsonrpc": "2.0", "id": ident, "result": {"stopReason": "end_turn"}})


if __name__ == "__main__":
    main()
