#!/usr/bin/python3
"""Launch replay.py in a fresh Linux network namespace with only loopback."""
import fcntl
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys

if os.environ.get('TEAM03_NETNS_SETUP') != 'child':
    env = {'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8', 'TEAM03_NETNS_SETUP': 'child'}
    sys.exit(subprocess.run(['/usr/bin/unshare', '-Urn', sys.executable, '-IB', __file__, *sys.argv[1:]], env=env).returncode)

devs = [line.split(':', 1)[0].strip() for line in Path('/proc/net/dev').read_text().splitlines() if ':' in line]
if devs != ['lo']:
    raise SystemExit('Refusing to run: expected only a loopback device.')
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
    flags = struct.unpack('16sH22x', fcntl.ioctl(s, 0x8913, struct.pack('16sH22x', b'lo', 0)))[1]
    fcntl.ioctl(s, 0x8914, struct.pack('16sH22x', b'lo', flags | 1))
os.execv(sys.executable, [sys.executable, '-IB', str(Path(__file__).with_name('replay.py')), *sys.argv[1:]])
