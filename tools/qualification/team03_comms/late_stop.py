#!/usr/bin/python3 -B
"""Qualification fixture: a late matching completion must not become a confirmed Stop."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time

from replay import MODEL, Owner, check, emit, event, output, until

BASE = '8ccafec90133470a55f604aa9a3330e95c9aa419'
PROMPT = 'synthetic delayed stop'
BEFORE = 'Visible before Stop.'
LATE = 'LATE-FIXTURE-CANARY'
NOTICE = 'Stop was requested, but Codex reported this turn completed. Cancellation was not confirmed.'
PREFIX = 'team03-late-stop-'
STOP_FLOW = ['dispatch', 'interrupt', 'late-ack-text-and-wrong-thread', 'matching-completed']
DUPLICATE_EXIT = 73
CONTROL_BUDGET = 2.0


class TimedLines:
    """Use raw pipes so select sees duplicate frames already buffered in userspace."""
    def __init__(self, fd):
        self.fd, self.pending = fd, b''

    def ready(self, timeout=0.0):
        return bool(self.pending or select.select([self.fd], [], [], timeout)[0])

    def next(self, method=None, timeout=2):
        end = time.monotonic() + timeout
        while b'\n' not in self.pending:
            left = end - time.monotonic()
            check(left > 0 and select.select([self.fd], [], [], left)[0], 'timed out reading fixture frame')
            chunk = os.read(self.fd, 8192)
            check(chunk, 'fixture protocol EOF')
            self.pending += chunk
            check(len(self.pending) < 262144, 'fixture frame too large')
        line, self.pending = self.pending.split(b'\n', 1)
        msg = json.loads(line)
        check(method is None or msg.get('method') == method, 'unexpected fixture method')
        return msg


def events_in_order(home):
    path = home / 'events'
    return path.read_text().splitlines() if path.is_file() else []


def release(home, name):
    (home / name).touch(exist_ok=False)


def await_gate(home, gate, native, interrupt):
    deadline = time.monotonic() + CONTROL_BUDGET
    # Give any buffered extra RPC priority over observing release. A real
    # second native interrupt is banned independently of final state.
    while True:
        if native.ready(.01):
            extra = native.next()
            if extra == interrupt:
                event(home, 'duplicate-interrupt')
                raise SystemExit(DUPLICATE_EXIT)
            raise AssertionError('unexpected fixture frame after native interrupt')
        if (home / gate).is_file():
            return
        check(time.monotonic() < deadline, 'fixture barrier timed out')


def actor():
    home = Path(os.environ['CODEX_HOME']).resolve()
    check(home.name == 'native' and home.parent.name == 'A' and home.parent.parent.name.startswith(PREFIX)
          and Path.cwd().resolve() == home.parent / 'project', 'fixture root mismatch')
    native = TimedLines(sys.stdin.fileno())
    emit(id=native.next('initialize')['id'], result={'userAgent': 'codex-cli/0.177.4 (synthetic)'})
    native.next('initialized')
    emit(id=native.next('account/read')['id'], result={'account': {'type': 'chatgpt'}})
    thread, turn = 'late-stop-session', 'late-stop-turn'
    req = native.next('thread/start')
    check(req['params']['approvalPolicy'] == 'untrusted' and req['params']['sandbox'] == 'read-only'
          and req['params']['model'] == MODEL, 'fixture start policy mismatch')
    emit(id=req['id'], result={
        'thread': {'id': thread, 'status': {'type': 'idle'}, 'turns': []},
        'approvalPolicy': 'untrusted', 'approvalsReviewer': 'user', 'cwd': str(Path.cwd()),
        'sandbox': {'type': 'readOnly', 'networkAccess': False}, 'model': MODEL,
    })
    req = native.next('turn/start')
    check(req['params']['threadId'] == thread and req['params']['input'][0]['text'] == PROMPT,
          'fixture dispatch mismatch')
    event(home, 'dispatch')
    active = {'id': turn, 'status': 'inProgress', 'items': []}
    emit(id=req['id'], result={'turn': active})
    emit(method='turn/started', params={'threadId': thread, 'turn': active})
    emit(method='item/agentMessage/delta',
         params={'threadId': thread, 'turnId': turn, 'itemId': 'out', 'delta': BEFORE})
    interrupt = native.next('turn/interrupt')
    check(interrupt == {'id': 'interrupt', 'method': 'turn/interrupt',
                        'params': {'threadId': thread, 'turnId': turn}}, 'fixture interrupt mismatch')
    event(home, 'interrupt')
    await_gate(home, 'release-late', native, interrupt)
    emit(id=interrupt['id'], result={})
    emit(method='item/agentMessage/delta',
         params={'threadId': thread, 'turnId': turn, 'itemId': 'out', 'delta': LATE})
    emit(method='turn/completed',
         params={'threadId': 'unrelated-fixture-session', 'turnId': turn,
                 'turn': dict(active, status='interrupted')})
    event(home, 'late-ack-text-and-wrong-thread')
    await_gate(home, 'release-terminal', native, interrupt)
    # Record before output: the host may immediately reap this child.
    event(home, 'matching-completed')
    emit(method='turn/completed',
         params={'threadId': thread, 'turnId': turn, 'turn': dict(active, status='completed')})


class StopOwner(Owner):
    def __init__(self, root):
        super().__init__(root, 'A', 0)
        shutil.copyfile(__file__, self.actor)
        shutil.copyfile(Path(__file__).with_name('replay.py'), self.root / 'replay.py')


@contextmanager
def fixture_peer(o):
    with subprocess.Popen([str(o.actor), 'app-server'], cwd=o.root / 'project',
                          env={'CODEX_HOME': str(o.native), 'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8'},
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as proc:
        def send(**frame):
            proc.stdin.write(json.dumps(frame).encode() + b'\n')
            proc.stdin.flush()
        try:
            yield proc, send, TimedLines(proc.stdout.fileno())
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(3)


def fixture_control():
    for duplicate in (False, True):
        with tempfile.TemporaryDirectory(prefix=PREFIX) as root:
            o = StopOwner(Path(root))
            with fixture_peer(o) as (proc, send, recv):
                send(id='init', method='initialize')
                check(recv.next()['id'] == 'init', 'initialize failed')
                send(method='initialized')
                send(id='account', method='account/read')
                check(recv.next()['id'] == 'account', 'account fixture failed')
                send(id='thread', method='thread/start',
                     params={'sandbox': 'read-only', 'approvalPolicy': 'untrusted', 'model': MODEL})
                thread = recv.next()['result']['thread']['id']
                send(id='turn', method='turn/start',
                     params={'threadId': thread, 'input': [{'type': 'text', 'text': PROMPT}]})
                turn = recv.next()['result']['turn']['id']
                recv.next('turn/started')
                check(recv.next('item/agentMessage/delta')['params']['delta'] == BEFORE, 'opening text missing')
                interrupt = {'id': 'interrupt', 'method': 'turn/interrupt',
                             'params': {'threadId': thread, 'turnId': turn}}
                send(**interrupt)
                until(lambda: events_in_order(o.native) == STOP_FLOW[:2], 'missing first interrupt', 1)
                check(not recv.ready(.050), 'released late output before barrier')
                release(o.native, 'release-late')
                check(recv.next() == {'id': 'interrupt', 'result': {}}, 'missing late interrupt ACK')
                check(recv.next('item/agentMessage/delta')['params']['delta'] == LATE, 'late delta missing')
                wrong = recv.next('turn/completed')['params']
                check(wrong['threadId'] != thread and wrong['turn']['id'] == turn
                      and wrong['turn']['status'] == 'interrupted', 'wrong-thread control missing')
                check(not recv.ready(.050), 'released matching terminal before barrier')
                if duplicate:
                    send(**interrupt)
                    check(proc.wait(2) == DUPLICATE_EXIT and events_in_order(o.native) ==
                          STOP_FLOW[:3] + ['duplicate-interrupt'], 'sent duplicate interrupt was not rejected')
                    check(not (o.native / 'release-terminal').exists(), 'negative unexpectedly released terminal')
                else:
                    release(o.native, 'release-terminal')
                    terminal = recv.next('turn/completed')['params']
                    check(terminal['threadId'] == thread and terminal['turnId'] == turn
                          and terminal['turn']['status'] == 'completed', 'matching completion missing')
                    check(proc.wait(2) == 0 and events_in_order(o.native) == STOP_FLOW, 'wrong fixture phase order')
    output('late_stop_fixture_control', integrated_product_run=False, network_used=False, positive_dispatches=1,
           positive_interrupts=1, held_late_ack_delta_and_foreign_terminal=True, held_matching_completion=True,
           matching_terminal='completed', duplicate_native_interrupt_rejected=True, negative_exit=DUPLICATE_EXIT)


def project_row(o, thread):
    v = o.api('chat')
    check(len(v['threads']) == 1 and v['inbox'] == [], 'new thread or unexpected peer receipt')
    return o.row(thread, v)


def verify_row(row, turn, stopping):
    check(row['turnId'] == turn and row['status'] == ('running' if stopping else 'completed')
          and row['stopping'] == stopping and not row['approval'] and 'retryReported' not in row,
          'wrong turn, Stop state or native event')
    expected = [('user', PROMPT), ('assistant', BEFORE), ('system', 'Interrupt requested.')]
    if not stopping:
        expected.append(('context', NOTICE))
    check([(m['role'], m['text']) for m in row['messages']] == expected, 'duplicate or stale terminal text')


def runtime(binary, sha, product_ref):
    check(product_ref == BASE, 'record the exact clean product source ref')
    check(re.fullmatch('[0-9a-f]{64}', sha) and hashlib.sha256(binary.read_bytes()).hexdigest() == sha,
          'server SHA-256 mismatch')
    devs = [line.split(':', 1)[0].strip() for line in Path('/proc/net/dev').read_text().splitlines() if ':' in line]
    check(devs == ['lo'], 'integrated run requires an isolated loopback-only namespace')
    with tempfile.TemporaryDirectory(prefix=PREFIX) as root:
        o = StopOwner(Path(root))
        with o.running(binary):
            send = {'projectId': o.project, 'requestId': 'late-stop-intent', 'provider': 'codex',
                    'prompt': PROMPT, 'model': MODEL}
            thread = o.api('chat/send', send)['selectedThreadId']
            def visible():
                r = project_row(o, thread)
                return r if any(m['text'] == BEFORE for m in r['messages']) else False
            started = until(visible, 'provider turn did not visibly start')
            check(started['status'] == 'running' and events_in_order(o.native) == ['dispatch'], 'unexpected start')
            turn = started['turnId']
            stop = {'projectId': o.project, 'threadId': thread, 'turnId': turn}
            o.api('chat/interrupt', stop)
            until(lambda: events_in_order(o.native) == STOP_FLOW[:2], 'native interrupt not seen', 1)
            verify_row(project_row(o, thread), turn, stopping=True)
            o.api('chat/interrupt', stop, status=409)
            release(o.native, 'release-late')
            until(lambda: events_in_order(o.native) == STOP_FLOW[:3], 'late frames did not arrive', 1)
            start = time.monotonic()
            while time.monotonic() - start < .20:
                verify_row(project_row(o, thread), turn, stopping=True)
                time.sleep(.025)
            check(events_in_order(o.native) == STOP_FLOW[:3], 'provider dispatched or interrupted again')
            release(o.native, 'release-terminal')
            until(lambda: project_row(o, thread)['status'] == 'completed', 'late completion not settled', 2)
            terminal = project_row(o, thread)
            verify_row(terminal, turn, stopping=False)
            check(o.api('chat/send', send)['selectedThreadId'] == thread, 'replay changed selection')
            check(project_row(o, thread) == terminal, 'replay changed transcript or terminal')
        with o.running(binary):
            check(project_row(o, thread) == terminal, 'restart changed transcript or terminal')
            check(events_in_order(o.native) == STOP_FLOW, 'provider dispatched or interrupted again after Stop')
        output('late_stop_runtime', product_source_ref=product_ref, server_sha256=sha, accepted_stop_posts=1,
               duplicate_stop_http_status=409, stdio_interrupts=1, provider_dispatches=1,
               late_text_excluded=True, mismatched_terminal_excluded=True, matching_terminal='completed',
               cancellation_confirmed=False, request_replay_and_restart_unchanged=True)


if __name__ == '__main__':
    if sys.argv[1:2] == ['app-server']:
        actor()
    else:
        parser = argparse.ArgumentParser()
        mode = parser.add_mutually_exclusive_group(required=True)
        mode.add_argument('--fixture-control', action='store_true')
        mode.add_argument('--server', type=Path)
        parser.add_argument('--binary-sha256')
        parser.add_argument('--product-source-ref', help='operator-verified exact source baseline of server bytes')
        args = parser.parse_args()
        if args.fixture_control:
            fixture_control()
        else:
            if not args.binary_sha256 or not args.product_source_ref:
                parser.error('--server requires --binary-sha256 and --product-source-ref')
            runtime(args.server.resolve(), args.binary_sha256, args.product_source_ref)
