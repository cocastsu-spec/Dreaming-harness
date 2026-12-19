#!/usr/bin/python3 -B
"""Qualification only: reopen Direct chat while a persisted Stop is unresolved."""
import argparse
from collections import Counter
import hashlib
import os
from pathlib import Path
import re
import select
import shutil
import sys
import tempfile
import time

from late_stop import BEFORE, PREFIX, PROMPT, STOP_FLOW, StopOwner, actor, events_in_order, release, verify_row
from replay import MODEL, check, output, until

BASE = 'a863a7d3ca96cb0c771b27178994915bedabce27'
RESTART_NOTE = 'Host restarted during delivery. The turn was not replayed. Start a new conversation.'
HELD_FLOW = STOP_FLOW[:3]


class RestartOwner(StopOwner):
    def __init__(self, root):
        super().__init__(root)
        shutil.copyfile(Path(__file__).with_name('late_stop.py'), self.root / 'late_stop.py')
        shutil.copyfile(__file__, self.actor)


def counted_actor():
    home = Path(os.environ['CODEX_HOME']).resolve()
    check(home.name == 'native' and home.parent.name == 'A' and home.parent.parent.name.startswith(PREFIX)
          and Path.cwd().resolve() == home.parent / 'project', 'fixture root mismatch')
    with (home / 'app-server-launches').open('a') as sink:
        print(os.getpid(), file=sink)
    actor()  # Keep the existing actor and both barriers unchanged.


def launches(o):
    path = o.native / 'app-server-launches'
    return path.read_text().splitlines() if path.is_file() else []


def exact_row(snapshot, project, thread, turn=None):
    check(snapshot['projectId'] == project and len(snapshot['threads']) == 1 and snapshot['inbox'] == [],
          'restarted or live snapshot has the wrong project or thread population')
    row = snapshot['threads'][0]
    check(row['id'] == thread and (turn is None or row['turnId'] == turn), 'wrong Direct thread or turn')
    return row


def store_identity(o):
    result = (o.root / 'data' / 'dreaming.sqlite3').stat()
    return result.st_dev, result.st_ino


def held(o):
    return ((o.native / 'release-late').is_file() and not (o.native / 'release-terminal').exists()
            and events_in_order(o.native) == HELD_FLOW)


def verify_reopened(row, pending):
    check(row['status'] == 'failed' and row['stopping'] is False and row['approval'] is None
          and 'retryReported' not in row, 'restart did not resolve the unconfirmed local state as failed')
    rows = row['messages']
    check(len(rows) == len(pending) + 1 and rows[:-1] == pending, 'restart rewrote prior transcript')
    note = rows[-1]
    check((note['role'], note['text']) == ('system', RESTART_NOTE),
          'wrong recovery note (must not claim cancellation was confirmed)')


def runtime(server, digest, product_ref):
    check(product_ref == BASE, 'record the operator-verified exact clean source ref')
    check(re.fullmatch('[0-9a-f]{64}', digest) and hashlib.sha256(server.read_bytes()).hexdigest() == digest,
          'server SHA-256 mismatch')
    devs = [line.split(':', 1)[0].strip() for line in Path('/proc/net/dev').read_text().splitlines() if ':' in line]
    check(devs == ['lo'], 'integrated run requires an isolated loopback-only namespace')
    check(hasattr(os, 'pidfd_open'), 'Linux pidfd support required to witness the original actor exit')

    with tempfile.TemporaryDirectory(prefix=PREFIX) as temp:
        o = RestartOwner(Path(temp))
        child_fd = None
        try:
            with o.running(server):
                project, owned_store = o.project, store_identity(o)
                send = {'projectId': project, 'requestId': 'late-stop-restart', 'provider': 'codex',
                        'model': MODEL, 'prompt': PROMPT}
                thread = o.api('chat/send', send)['selectedThreadId']

                def visible():
                    row = exact_row(o.api('chat'), project, thread)
                    return row if any(m['text'] == BEFORE for m in row['messages']) else False

                started = until(visible, 'no visible start from the original provider turn')
                check(started['status'] == 'running' and events_in_order(o.native) == ['dispatch'],
                      'unexpected original start state')
                only_actor = launches(o)
                check(len(only_actor) == 1 and int(only_actor[0]) > 1, 'expected one owned provider app-server')
                child_fd = os.pidfd_open(int(only_actor[0]))
                turn = started['turnId']
                stop = {'projectId': project, 'threadId': thread, 'turnId': turn}
                accepted = o.api('chat/interrupt', stop)  # Assert authentic host HTTP 200.
                verify_row(exact_row(accepted, project, thread, turn), turn, stopping=True)
                until(lambda: events_in_order(o.native) == STOP_FLOW[:2], 'original native interrupt not seen', 1)
                check(not (o.native / 'release-late').exists() and not (o.native / 'release-terminal').exists(),
                      'gate advanced before accepted Stop/first interrupt')
                release(o.native, 'release-late')
                until(lambda: held(o), 'late frames did not arrive at the closed terminal latch', 1)
                pending = exact_row(o.api('chat'), project, thread, turn)
                verify_row(pending, turn, stopping=True)
                check(held(o) and launches(o) == only_actor and not select.select([child_fd], [], [], 0)[0],
                      'terminal advanced or original fixture actor was not live before shutdown')
                # Leaving this scope ends and waits for the owned scratch host.
                # Keep the matching terminal latch CLOSED for the entire case.
            check(select.select([child_fd], [], [], 2)[0], 'old fixture actor did not exit after host shutdown')
            with o.running(server):
                check(o.project == project and store_identity(o) == owned_store, 'reopen changed owned store or project')
                start = time.monotonic()
                reads = 0
                while True:
                    row = exact_row(o.api('chat'), project, thread, turn)
                    verify_reopened(row, pending['messages'])
                    check(held(o) and launches(o) == only_actor, 'new actor/turn/interrupt or unheld terminal after reopen')
                    reads += 1
                    if time.monotonic() - start >= .35:
                        break
                    time.sleep(.025)
            check(o.posts == Counter({'chat/send': 1, 'chat/interrupt': 1}), 'unexpected chat command on reopen')
        finally:
            if child_fd is not None:
                os.close(child_fd)
    output('late_stop_restart_runtime', product_source_ref=product_ref, server_sha256=digest,
           stop_http_status=200, accepted_stop_posts=1, original_actor_exited=True,
           provider_app_server_invocations=1, provider_turn_starts=1, native_interrupts=1,
           late_latch_released=True, matching_terminal_latch_never_released=True,
           same_store_project_thread_turn=True, authenticated_gets_after_reopen=reads,
           host_status='failed', host_stopping=False, provider_cancellation_confirmed=False,
           original_stop_note_count=1, restart_note_count=1, chat_posts_after_reopen=0)


if __name__ == '__main__':
    if sys.argv[1:2] == ['app-server']:
        counted_actor()
    else:
        parser = argparse.ArgumentParser()
        parser.add_argument('--server', required=True, type=Path)
        parser.add_argument('--binary-sha256', required=True)
        parser.add_argument('--product-source-ref', required=True,
                            help='operator-verified exact clean source baseline of server bytes')
        args = parser.parse_args()
        runtime(args.server.resolve(), args.binary_sha256, args.product_source_ref)
