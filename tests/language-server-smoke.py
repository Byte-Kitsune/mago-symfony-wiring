#!/usr/bin/env python3
"""Edit a file repeatedly in `mago language-server`; the extension must keep answering in one worker.

Usage: language-server-smoke.py PROJECT FILE DIAGNOSTIC_CODE [EDITS]
Edits stay in memory and outnumber the 16 engine sessions of the single worker this test configures. They empty and
restore the file in turn: Mago moves known diagnostics along with an edit and runs after-analysis hooks only once
edits pause for a second (since 1.74.1), so only a diagnostic that returns proves a new analysis.
"""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time

project = Path(sys.argv[1]).resolve()
file = project / sys.argv[2]
code = sys.argv[3]
edits = int(sys.argv[4]) if len(sys.argv) > 4 else 40
mago = os.environ.get('MAGO_BIN', str(Path(__file__).resolve().parent.parent / 'vendor/bin/mago'))
config = tempfile.NamedTemporaryFile('w', suffix='.toml')
settings = (project / 'mago.toml').read_text()
if settings.count('\ncommand = ') != 1:
    raise RuntimeError('The project must configure exactly one extension host.')
config.write(settings.replace('\ncommand = ', f'\nworkers = 1\nworking-directory = {json.dumps(str(project))}\ncommand = ', 1))
config.flush()
server = subprocess.Popen([mago, '--workspace', str(project), '--config', config.name, 'language-server'], cwd=project, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
messages: queue.Queue = queue.Queue()


def read() -> None:
    while True:
        length = None
        while (header := server.stdout.readline()) not in (b'\r\n', b'\n'):
            if not header:
                messages.put(None)
                return
            if header.lower().startswith(b'content-length:'):
                length = int(header.split(b':')[1])
        messages.put(json.loads(server.stdout.read(length)))


def send(message: dict) -> None:
    body = json.dumps({'jsonrpc': '2.0', **message}).encode()
    server.stdin.write(b'Content-Length: %d\r\n\r\n' % len(body) + body)
    server.stdin.flush()


def wait(done, what: str) -> None:
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        try:
            message = messages.get(timeout=0.5)
        except queue.Empty:
            continue
        if message is None:
            raise RuntimeError('The language server exited.')
        method = message.get('method')
        if method in ('window/showMessage', 'window/logMessage') and 'extension hosts are off' in message['params']['message']:
            raise RuntimeError(message['params']['message'])
        if method and 'id' in message:
            items = message.get('params', {}).get('items', [])
            send({'id': message['id'], 'result': [None] * len(items) if method == 'workspace/configuration' else None})
        if done(message):
            return
    raise RuntimeError('Timed out: ' + what)


def published(message: dict) -> bool:
    return message.get('method') == 'textDocument/publishDiagnostics' and message['params']['uri'] == file.as_uri()


def diagnostic_line(message: dict):
    if not published(message):
        return None
    return next((item['range']['start']['line'] for item in message['params']['diagnostics'] if item.get('code') == code), None)


threading.Thread(target=read, daemon=True).start()
try:
    root = project.as_uri()
    send({'id': 1, 'method': 'initialize', 'params': {'processId': None, 'rootUri': root, 'workspaceFolders': [{'uri': root, 'name': 'smoke'}], 'capabilities': {}}})
    wait(lambda message: message.get('id') == 1, 'initialize')
    send({'method': 'initialized', 'params': {}})
    source = file.read_text()
    send({'method': 'textDocument/didOpen', 'params': {'textDocument': {'uri': file.as_uri(), 'languageId': 'php', 'version': 0, 'text': source}}})
    first = []
    wait(lambda message: (line := diagnostic_line(message)) is not None and not first.append(line), 'first diagnostic')
    for edit in range(1, edits + 1):
        empty = edit % 2 == 1
        text = '<?php\n' if empty else source.replace('<?php\n', '<?php\n' + '\n' * edit, 1)
        send({'method': 'textDocument/didChange', 'params': {'textDocument': {'uri': file.as_uri(), 'version': edit}, 'contentChanges': [{'text': text}]}})
        if empty:
            wait(lambda message: published(message) and diagnostic_line(message) is None, f'empty file after edit {edit}')
            time.sleep(1.5)  # let the hooks see the empty file, so that the diagnostic cannot be a kept one
        else:
            wait(lambda message: diagnostic_line(message) == first[0] + edit, f'diagnostic after edit {edit}')
    print(f'Language server kept the extension through {edits} edits')
finally:
    server.kill()
