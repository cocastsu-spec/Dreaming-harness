#!/usr/bin/python3
"""Team03: two isolated owners replay acknowledged peer sends into controlled failures.
The app-server child and the 429 HTTP service below are protocol fixtures, not Codex or FreeLLMAPI.
No real keys, provider, UI, or secrets. Logs contain only allowlisted counters and labels.
"""
import argparse
from collections import Counter
from contextlib import contextmanager
import hashlib
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit
from uuid import uuid4

BASE = '680fd31832077d87f1e84eac6b6a22beede74430'
MODEL = 'comms-fixture'
HOST = '127.0.0.1'
HELD_RETRY_AFTER = 1
HELD_429 = {'error': {'code': 'quota_exceeded', 'type': 'rate_limit_error',
                     'message': 'Synthetic held-out quota limit (fixture only).'}}
HELD_PAYLOAD = {'model': MODEL, 'input': 'synthetic-held-out'}


def check(condition, label):
    if not condition:
        raise AssertionError(label)


def output(label, **fields):
    print(json.dumps({'phase': label, **fields}, sort_keys=True), flush=True)


def request(port, path, body=None, headers=None, *, capture_headers=False):
    c = HTTPConnection(HOST, port, timeout=5)
    try:
        c.request('POST' if body is not None else 'GET', path,
                  json.dumps(body).encode() if body is not None else None,
                  {'Content-Type': 'application/json', **(headers or {})})
        r = c.getresponse()
        data = json.loads(r.read() or b'null')
        if capture_headers:
            return r.status, data, r.getheader('Retry-After'), r.getheader('Content-Type')
        return r.status, data, r.getheader('Set-Cookie', '').split(';')[0]
    finally:
        c.close()


def held_out_response(port):
    code, body, header, ctype = request(port, '/v1/responses', HELD_PAYLOAD, capture_headers=True)
    check((code, body, header, ctype) == (429, HELD_429, str(HELD_RETRY_AFTER), 'application/json'),
          'wrong held-out HTTP status, Retry-After, MIME type or JSON')


def until(fn, label, timeout=10):
    end = time.monotonic() + timeout
    while True:
        result = fn()
        if result:
            return result
        check(time.monotonic() < end, label)
        time.sleep(.025)


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def result(self, code, value, retry_after=None):
        raw = json.dumps(value).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(raw)))
        if retry_after is not None:
            self.send_header('Retry-After', str(retry_after))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        if self.path != '/v1/models':
            return self.result(404, {})
        return self.result(200, {'object': 'list', 'data': [{'id': MODEL, 'object': 'model'}]})

    def do_POST(self):
        if self.path != '/v1/responses':
            return self.result(404, {})
        raw = self.rfile.read(int(self.headers['Content-Length']))
        # Exact body, synthetic controls only. Reject other input without logging.
        body = json.loads(raw)
        if body not in [{'model': MODEL, 'input': 'synthetic-' + u} for u in ('A', 'B', 'success', 'held-out')]:
            return self.result(400, {})
        with self.server.lock:
            self.server.calls[body['input'].removeprefix('synthetic-')] += 1
        if body == HELD_PAYLOAD:
            return self.result(429, HELD_429, retry_after=HELD_RETRY_AFTER)
        if body['input'] == 'synthetic-success':
            return self.result(200, {'object': 'response', 'output_text': 'Fixture result.'})
        return self.result(429, {'error': {'code': 'rate_limit_exceeded', 'type': 'rate_limit_error'}})


@contextmanager
def upstream():
    http = ThreadingHTTPServer((HOST, 0), Upstream)
    http.calls, http.lock = Counter(), threading.Lock()
    t = threading.Thread(target=http.serve_forever, daemon=True)
    t.start()
    try:
        yield http
    finally:
        http.shutdown()
        http.server_close()
        t.join()


def event(home, name):
    with (home / 'events').open('a') as sink:
        print(name, file=sink)


def events(home):
    name = home / 'events'
    return Counter(name.read_text().splitlines() if name.exists() else [])


def read(method=None):
    raw = sys.stdin.buffer.readline()
    check(raw, 'missing protocol input')
    msg = json.loads(raw)
    check(method is None or msg.get('method') == method, 'unexpected protocol method')
    return msg


def emit(**body):
    print(json.dumps(body), flush=True)


def provider():
    # This fixture is installed only into an owned temporary directory by main().
    home = Path(os.environ['CODEX_HOME']).resolve()
    conf = json.loads((home / 'fixture.json').read_text())
    check(home.name == 'native' and Path.cwd().resolve() == home.parent / 'project'
          and (home.parent.parent.name.startswith('team03-comms-')
               or (home.parent.parent.name == 'success-control'
                   and home.parent.parent.parent.name.startswith('team03-comms-'))), 'unexpected fixture root')
    who, port, success, held_out = conf['user'], conf['port'], conf['success'], conf['heldOut']
    check(who in ('A', 'B') and 0 < port < 65536 and (not held_out or (who == 'A' and not success)), 'fixture config')
    init = read('initialize')
    emit(id=init['id'], result={'userAgent': 'codex-cli/0.177.4 (synthetic)'})
    read('initialized')
    emit(id=read('account/read')['id'], result={'account': {'type': 'chatgpt'}})
    req = read()
    p = req['params']
    check(p['sandbox'] == 'read-only' and p['model'] == MODEL and p['approvalPolicy'] == 'untrusted',
          'not fixture read-only profile')
    if req['method'] == 'thread/start':
        tid = 'fixture-' + uuid4().hex
        turns = []
    else:
        tid = p['threadId']
        check(req['method'] == 'thread/resume' and re.fullmatch('fixture-[0-9a-f]{32}', tid), 'resume binding')
        turns = json.loads((home / tid).read_text())
    emit(id=req['id'], result={'thread': {'id': tid, 'status': {'type': 'idle'}, 'turns': turns},
                               'cwd': str(Path.cwd()), 'model': MODEL, 'modelProvider': 'openai',
                               'approvalPolicy': 'untrusted', 'approvalsReviewer': 'user',
                               'sandbox': {'type': 'readOnly', 'networkAccess': False}})
    turn = read('turn/start')
    check(turn['params']['threadId'] == tid, 'turn binding')
    prompt = turn['params']['input'][0]['text']
    if prompt in ('synthetic sender', 'synthetic recipient'):
        kind = 'setup'
    elif prompt.startswith('Compose one concise question') and prompt.endswith('synthetic handoff'):
        kind = 'compose'
    else:
        b = json.loads(prompt)
        check(b['type'] == 'untrusted_peer_message', 'unexpected peer traffic')
        if b['payload'] == {'question': 'Fixture question?'} and b.get('replyTo') is None:
            kind = 'delivery'
        else:
            check(success and b['payload'] == {'reply': 'Fixture result.'}
                  and bool(b.get('replyTo')), 'unexpected reply traffic')
            kind = 'returned-result'
    event(home, 'start:' + kind)
    ident = 'turn-' + uuid4().hex
    snapshot = {'id': ident, 'status': 'inProgress', 'items': []}
    emit(id=turn['id'], result={'turn': snapshot})
    emit(method='turn/started', params={'threadId': tid, 'turn': snapshot})
    if kind != 'delivery' or success:
        if kind == 'delivery':
            event(home, 'ack:delivery')
            code, response, _ = request(port, '/v1/responses', {'model': MODEL, 'input': 'synthetic-success'})
            check(code == 200 and response['output_text'] == 'Fixture result.', 'missing fixture result')
            event(home, 'upstream:200')
        text = {'setup': 'Fixture ready.', 'compose': 'Fixture question?',
                'delivery': 'Fixture result.', 'returned-result': 'Fixture summary.'}[kind]
        emit(method='item/agentMessage/delta', params={'threadId': tid, 'turnId': ident, 'itemId': 'out',
             'delta': text})
        terminal = dict(snapshot, status='completed')
        (home / tid).write_text(json.dumps(turns + [terminal]))
    else:
        event(home, 'ack:delivery')
        if held_out:
            held_out_response(port)
            event(home, 'header:retry-after')
        else:
            code, _, _ = request(port, '/v1/responses', {'model': MODEL, 'input': 'synthetic-' + who})
            check(code == 429, 'upstream returned other than 429')
        event(home, 'upstream:429')
        # Deliberately pass only the terminal type/status; no provider body or
        # Retry-After header is available at Dreaming's stdio boundary here.
        error = {'message': 'Fixture rate limited.', 'codexErrorInfo':
                 {'responseTooManyFailedAttempts': {'httpStatusCode': 429}}}
        if held_out:
            terminal = dict(snapshot, status='failed', error=error)
        elif who == 'B':
            emit(method='error', params={'threadId': tid, 'turnId': ident, 'willRetry': True, 'error': error})
            stop = read('turn/interrupt')
            check(stop['params'] == {'threadId': tid, 'turnId': ident}, 'unmatched interrupt')
            event(home, 'stop:delivery')
            terminal = dict(snapshot, status='interrupted')
        else:
            until((home / 'release-A').is_file, 'A gate not released', 30)
            terminal = dict(snapshot, status='failed', error=error)
    emit(method='turn/completed', params={'threadId': tid, 'turn': terminal})


class Owner:
    def __init__(self, root, who, port, success=False, held_out=False):
        self.who, self.root = who, root / who
        self.held_out = held_out
        self.posts = Counter()
        self.root.mkdir()
        self.native = self.root / 'native'
        for sub in ['native', 'project', 'assets', 'home']:
            (self.root / sub).mkdir()
        for name in ['index.html', 'boot.js', 'app.css', 'dreaming_web.js', 'dreaming_web_bg.wasm']:
            (self.root / 'assets' / name).write_bytes(b'fixture; API only')
        (self.native / 'fixture.json').write_text(json.dumps({
            'user': who, 'port': port, 'success': success, 'heldOut': held_out,
        }))
        self.actor = self.root / 'provider'
        shutil.copyfile(__file__, self.actor)
        self.actor.chmod(0o700)
        self.cookie = ''
        self.id = None

    @contextmanager
    def running(self, binary):
        root = self.root
        proc = subprocess.Popen([str(binary), str(root / 'data'), str(root / 'project'), str(root / 'assets')],
                                cwd=root, env={'HOME': str(root / 'home'), 'CODEX_HOME': str(self.native),
                                     'DREAMING_CODEX_BIN': str(self.actor), 'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8'},
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            check(select.select([proc.stdout], [], [], 8)[0], 'server startup timeout')
            line = proc.stdout.readline()
            check(line, 'server startup failed')
            ready = json.loads(line)
            url = urlsplit(ready['url'])
            check(url.scheme == 'http' and url.hostname == HOST and url.port and not url.username, 'nonlocal host')
            self.port, self.cookie = url.port, ''
            status, _, cookie = request(self.port, '/api/v1/pair', {'token': ready.pop('token')},
                                        {'Origin': f'http://{HOST}:{self.port}'})
            check(status == 200 and cookie.startswith('dreaming_session='), 'pair failed')
            self.cookie = cookie
            self.project = self.api('chat')['projectId']
            yield self
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(6)
            proc.stdout.close()

    def api(self, path, data=None, status=200, cookie=None):
        if data is not None:
            self.posts[path] += 1
        code, body, _ = request(self.port, '/api/v1/' + path, data,
                                {'Origin': f'http://{HOST}:{self.port}',
                                 'Cookie': self.cookie if cookie is None else cookie})
        check(code == status, f'{self.who} {path}: expected {status}, got {code}')
        return body

    def row(self, key, snapshot):
        return next(r for r in snapshot['threads'] if r['id'] == key)

    def setup(self):
        ids = []
        for role in ('sender', 'recipient'):
            body = {'requestId': 'seed-' + role, 'projectId': self.project, 'model': MODEL,
                    'provider': 'codex', 'prompt': 'synthetic ' + role}
            key = self.api('chat/send', body)['selectedThreadId']
            until(lambda: self.row(key, self.api('chat'))['status'] == 'completed', 'seed not completed')
            ids.append(key)
        self.sender, self.recipient = ids
        self.intent = {'projectId': self.project, 'requestId': 'same-replay-id', 'senderThreadId': ids[0],
                       'recipientThreadId': ids[1], 'prompt': 'synthetic handoff'}

    def confirmed(self):
        v = self.api('chat')
        rows = v['inbox']
        if not (len(rows) == 1 and rows[0]['stage'] == 'delivered' and events(self.native)['upstream:429']):
            return False
        r = rows[0]
        check(r['senderThreadId'] == self.sender and r['recipientThreadId'] == self.recipient
              and r['deliveredAtMs'] is not None and r['consumedAtMs'] is None and r['replyTo'] is None, 'wrong receipt')
        self.id = r['messageId']
        self.turn = self.row(self.recipient, v)['turnId']
        self.receipt = r
        return True

    def replay(self):
        v = self.api('messages/send', self.intent)
        check(v['inbox'] == [self.receipt] and self.row(self.recipient, v)['turnId'] == self.turn, 'replay changed receipt/turn')

    def verify(self, state, http):
        v = self.api('chat')
        check(v['inbox'] == [self.receipt], 'receipt changed')
        r = self.row(self.recipient, v)
        check(r['turnId'] == self.turn and r['status'] == state and len(v['threads']) == 2, 'wrong terminal or stray thread')
        check(not r.get('stopping') and not r.get('approval'), 'stale Stop or approval')
        check(r['messages'] == self.terminal_messages, 'terminal transcript changed')
        failure, interrupt = terminal_markers(r)
        check((failure, interrupt) == ((1, 0) if state == 'failed' else (0, 1)), 'duplicate or absent terminal note')
        check(sum(m['role'] == 'peer' for m in r['messages']) == 1 and
              [m['text'] for m in r['messages'] if m['role'] == 'assistant'] == ['Fixture ready.'],
              'unexpected peer input or generated result')
        observed = events(self.native)
        expected = Counter({'start:setup': 2, 'start:compose': 1, 'start:delivery': 1,
                            'ack:delivery': 1, 'upstream:429': 1})
        if state == 'interrupted':
            expected['stop:delivery'] = 1
        if self.held_out:
            expected['header:retry-after'] = 1
        source = 'held-out' if self.held_out else self.who
        check(observed == expected and http.calls[source] == 1, 'duplicate, missing or unexpected provider event')
        return observed


def terminal_markers(row):
    notes = [m['text'] for m in row['messages'] if m['role'] == 'system']
    return sum('rate or usage limit' in n for n in notes), notes.count('Interrupt requested.')


def unique_result(a, snapshot):
    rows = snapshot['inbox']
    check(len(rows) == 2, 'expected one question and one returned-result receipt')
    q, r = rows
    check(q['stage'] == 'replied' and q['replyTo'] is None and r['stage'] == 'consumed'
          and r['replyTo'] == q['messageId'] and r['messageId'] != q['messageId']
          and q['correlationId'] == r['correlationId']
          and [q['senderThreadId'], q['recipientThreadId']] == [a.sender, a.recipient]
          and [r['senderThreadId'], r['recipientThreadId']] == [a.recipient, a.sender]
          and r['text'] == 'Fixture result.', 'invalid returned-result receipt or binding')
    check(all(row['deliveredAtMs'] and row['consumedAtMs'] for row in rows), 'missing delivery/consumption')
    sender = a.row(a.sender, snapshot)
    recipient = a.row(a.recipient, snapshot)
    check(len(snapshot['threads']) == 2 and all(t['status'] == 'completed' for t in (sender, recipient)),
          'incomplete or unexpected thread')
    check([m['text'] for m in sender['messages'] if m['role'] == 'assistant']
          == ['Fixture ready.', 'Fixture question?', 'Fixture summary.'] and
          [m['text'] for m in recipient['messages'] if m['role'] == 'assistant']
          == ['Fixture ready.', 'Fixture result.'], 'duplicate or absent result in transcript')
    return rows, [(row['turnId'], row['messages']) for row in (sender, recipient)]


def success_control(binary, root, http):
    # Reuse owner label A but new disposable DB to avoid sharing 429 cooldown or state.
    root.mkdir()
    a = Owner(root, 'A', http.server_address[1], success=True)
    with a.running(binary):
        a.setup()
        a.api('messages/send', a.intent)
        def settled():
            snap = a.api('chat')
            return snap if len(snap['inbox']) == 2 and all(t['status'] == 'completed' for t in snap['threads']) else None
        original = unique_result(a, until(settled, 'no linked reply in positive control'))
        check(unique_result(a, a.api('messages/send', a.intent)) == original, 'success replay changed terminal contents')
    with a.running(binary):
        check(unique_result(a, a.api('messages/send', a.intent)) == original, 'success replay after restart changed terminal contents')
        for _ in range(8):
            time.sleep(.05)
            check(unique_result(a, a.api('chat')) == original, 'new result after readback')
    starts = events(a.native)
    check(starts == Counter({'start:setup': 2, 'start:compose': 1, 'start:delivery': 1, 'ack:delivery': 1,
                             'upstream:200': 1, 'start:returned-result': 1}) and http.calls['success'] == 1,
          'unexpected provider launches in success control')
    snap = {'inbox': original[0] + [original[0][1]]}
    try:
        unique_result(a, snap)
    except AssertionError as e:
        check(str(e) == 'expected one question and one returned-result receipt', 'wrong result-negative failure')
    else:
        raise AssertionError('accepted a duplicate linked result')
    output('success_control', returned_results=1, question_receipts=1, result_receipts=1,
           provider_delivery_starts=1, provider_result_starts=1, synthetic_http_200=1,
           stable_after_replay_and_restart=True, duplicate_result_rejected=True)


def verify_binary(binary, digest):
    check(binary.is_file(), 'supply an exact compiled server')
    check(re.fullmatch('[0-9a-f]{64}', digest) and hashlib.sha256(binary.read_bytes()).hexdigest() == digest,
          'server SHA-256 mismatch')


def main(binary, digest, negative=False):
    verify_binary(binary, digest)
    with tempfile.TemporaryDirectory(prefix='team03-comms-') as tmp, upstream() as http:
        p = http.server_address[1]
        code, body, _ = request(p, '/v1/models')
        check(code == 200 and body['data'][0]['id'] == MODEL, 'fake models failed')
        root = Path(tmp)
        a, b = [Owner(root, k, p) for k in 'AB']
        with a.running(binary), b.running(binary):
            check(a.project != b.project and a.cookie != b.cookie, 'fixture owners not isolated')
            a.api('chat', status=401, cookie=b.cookie)
            b.api('chat', status=401, cookie=a.cookie)
            for u in [a, b]:
                u.setup()
                u.api('messages/send', u.intent)
                until(u.confirmed, 'missing paired mailbox delivery/429')
                u.replay()
                u.api('messages/send', dict(u.intent, prompt='different synthetic body'), 409)
            check(a.id != b.id, 'owners unexpectedly share receipt')
            a.api('messages/send', b.intent, 409)
            b.api('messages/send', a.intent, 409)
            stop = {'projectId': b.project, 'threadId': b.recipient, 'turnId': b.turn}
            b.api('chat/interrupt', dict(stop, turnId=a.turn), 409)
            b.api('chat/interrupt', stop)
            until(lambda: b.row(b.recipient, b.api('chat'))['status'] == 'interrupted', 'B Stop not terminal')
            b.api('chat/interrupt', stop, 409)
            b.terminal_messages = b.row(b.recipient, b.api('chat'))['messages']
            b.replay()
            b.verify('interrupted', http)
            check(a.row(a.recipient, a.api('chat'))['status'] == 'running', 'B affected held A')
            (a.native / 'release-A').touch()
            until(lambda: a.row(a.recipient, a.api('chat'))['status'] == 'failed', 'A 429 not terminal')
            a.terminal_messages = a.row(a.recipient, a.api('chat'))['messages']
            a.replay()
            a.verify('failed', http)
            output('paired', receipt='delivered_not_consumed', controls='foreign_cookie_401_changed_id_body_or_owner_409',
                   while_A_held_B='interrupted', terminal_A='failed_rate_limit', requests_to_fake_per_owner=1, terminal_notes_per_owner=1, generated_results=0)
        with a.running(binary), b.running(binary):
            a.replay()
            b.replay()
            end = time.monotonic() + 1.25
            reads = 0
            while time.monotonic() < end:
                for u, state in [(a, 'failed'), (b, 'interrupted')]:
                    u.verify(state, http)
                    reads += 1
                time.sleep(.05)
            output('restart_and_authenticated_reads', window_ms=1250, reads=reads,
                   accepted_sends_replayed_without_new_starts=True, owner_A=dict(events(a.native)),
                   owner_B=dict(events(b.native)), post_responses=dict(http.calls))
            if negative:
                # Deliberately add a synthetic POST without a product launch: the normal
                # oracle must reject it. Separately add a duplicate fixture turn/start marker.
                check(request(p, '/v1/responses', {'model': MODEL, 'input': 'synthetic-A'})[0] == 429,
                      'negative-control POST not received')
                event(b.native, 'start:delivery')
                for u, state in [(a, 'failed'), (b, 'interrupted')]:
                    try:
                        u.verify(state, http)
                    except AssertionError as e:
                        check(str(e) == 'duplicate, missing or unexpected provider event', 'wrong failure')
                    else:
                        raise AssertionError('normal oracle missed injected duplicate')
                output('negative_control', injected_A='one extra HTTP POST', injected_B='one extra recorded turn/start',
                       normal_oracle_rejected_both=True)
        success_control(binary, root / 'success-control', http)
    output('driver_result', kind='negative_control_pass' if negative else 'paired_runtime_pass',
           fixture_base=BASE, server_sha256=digest, scope='paired API; simulated child and HTTP upstream')


def self_test():
    # Exercise the counter/oracle against an extra actual HTTP request, not a product test.
    with upstream() as http:
        port = http.server_address[1]
        check(request(port, '/v1/models')[0] == 200, 'no model')
        counts = lambda: [http.calls[k] for k in 'AB']
        for who in 'AB':
            check(request(port, '/v1/responses', {'model': MODEL, 'input': 'synthetic-' + who})[0] == 429, 'no 429')
        check(counts() == [1, 1], 'positive fixture oracle')
        check(request(port, '/v1/responses', {'model': MODEL, 'input': 'synthetic-A'})[0] == 429, 'duplicate not sent')
        check(counts() == [2, 1] and counts() != [1, 1], 'duplicate not detected')
        output('fixture_control', duplicate_detected=True, injected_http=429, counts=counts(), product_run=False)


def held_out_runtime(binary, digest):
    verify_binary(binary, digest)
    with tempfile.TemporaryDirectory(prefix='team03-comms-') as tmp, upstream() as http:
        a = Owner(Path(tmp), 'A', http.server_address[1], held_out=True)
        with a.running(binary):
            a.setup()
            a.api('messages/send', a.intent)
            until(a.confirmed, 'missing held-out delivery receipt or 429')
            until(lambda: a.row(a.recipient, a.api('chat'))['status'] == 'failed', 'missing held-out failure')
            terminal = a.api('chat')
            a.terminal_messages = a.row(a.recipient, terminal)['messages']
            sent_at_start = a.posts.copy()
            check(sent_at_start == Counter({'chat/send': 2, 'messages/send': 1}), 'unexpected app commands')
            # Observe with readback only past the header value, not just before it.
            start = time.monotonic()
            reads = 0
            while True:
                a.verify('failed', http)
                check(a.api('chat')['threads'] == terminal['threads'], 'held-out full transcript changed')
                reads += 2
                elapsed = time.monotonic() - start
                if elapsed >= HELD_RETRY_AFTER + 1:
                    break
                time.sleep(.05)
            check(a.posts == sent_at_start, 'unexpected session POST during observation')
            a.replay()  # Explicit, AFTER the read-only observation; not an automatic resend.
            a.verify('failed', http)
            check(a.api('chat')['threads'] == terminal['threads'], 'explicit replay changed terminal')
        with a.running(binary):
            a.verify('failed', http)
            check(a.api('chat')['threads'] == terminal['threads'], 'restart changed held-out terminal')
            check(a.posts == sent_at_start + Counter({'messages/send': 1}), 'unexpected readback commands')
        observed = events(a.native)
        output('held_out_runtime', fixture_base=BASE, server_sha256=digest,
               retry_after_at_stub_seconds=HELD_RETRY_AFTER, header_forwarded_to_dreaming=False,
               upstream_http=429, error_code=HELD_429['error']['code'], observed_ms=int(elapsed * 1000),
               authenticated_gets=reads, original_peer_send_posts=1, automatic_peer_send_posts=0,
               deliberate_replay_posts=1, upstream_posts=http.calls['held-out'],
               provider_delivery_starts=observed['start:delivery'], provider_new_turns_after_terminal=0,
               delivered_receipts=1, consumed_receipts=0, terminal_notes=1,
               generated_results=0, unchanged_after_replay_and_restart=True)


def held_out_control():
    with upstream() as http:
        p = http.server_address[1]
        check(request(p, '/v1/models')[0] == 200, 'no fake model list')
        held_out_response(p)
        check(http.calls == Counter({'held-out': 1}), 'wrong initial post count')
        held_out_response(p)  # A deliberate duplicate confirms the fake counter can detect it.
        check(http.calls == Counter({'held-out': 2}) and http.calls != Counter({'held-out': 1}),
              'held-out duplicate not detected')
        output('held_out_fixture_control', product_run=False, upstream_http=429,
               error_code=HELD_429['error']['code'], mime='application/json',
               retry_after_seconds=HELD_RETRY_AFTER, injected_duplicate_detected=True,
               allowed_posts=1, observed_posts=2)


if __name__ == '__main__':
    if 'app-server' in sys.argv[1:]:
        provider()
    else:
        parser = argparse.ArgumentParser()
        group = parser.add_mutually_exclusive_group(required=True)
        group.add_argument('--server', type=Path)
        group.add_argument('--fixture-control', action='store_true')
        parser.add_argument('--binary-sha256', help='digest of the supplied binary; does not attest its source')
        parser.add_argument('--negative-control', action='store_true')
        parser.add_argument('--held-out', action='store_true', help='run only the held-out Retry-After case')
        args = parser.parse_args()
        if args.held_out and args.negative_control:
            parser.error('--negative-control applies to the original suite')
        if args.fixture_control:
            (held_out_control if args.held_out else self_test)()
        else:
            if not args.binary_sha256:
                parser.error('--server requires --binary-sha256')
            if args.held_out:
                held_out_runtime(args.server.resolve(), args.binary_sha256)
            else:
                main(args.server.resolve(), args.binary_sha256, args.negative_control)
