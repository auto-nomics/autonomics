"""Run the gateway reconnect test against an isolated OpenSSH server on loopback."""

import contextlib
import getpass
import os
import pathlib
import shlex
import shutil
import socket
import subprocess
import tempfile
import threading

ssh, sshd, keygen = (shutil.which(name) for name in ("ssh", "sshd", "ssh-keygen"))
if not all((ssh, sshd, keygen)):
    raise SystemExit("Install OpenSSH client and server before running this test.")

with tempfile.TemporaryDirectory(
    prefix=".autonomics-ssh-test-", dir=pathlib.Path.home()
) as directory:
    root = pathlib.Path(directory)
    for name in ('host', 'client'):
        subprocess.run([keygen, '-q', '-t', 'ed25519', '-N', '', '-f', root / name], check=True)
    cfg = root / 'sshd.conf'
    cfg.write_text(f"""HostKey {root}/host
AuthorizedKeysFile {root}/client.pub
AllowUsers {getpass.getuser()}
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowAgentForwarding no
AllowTcpForwarding local
AllowStreamLocalForwarding local
X11Forwarding no
PermitTTY no
PidFile {root}/sshd.pid
""")
    with socket.socket() as listener, (root / 'sshd.log').open('wb') as log:
        listener.bind(('127.0.0.1', 0))
        listener.listen()
        listener.settimeout(0.05)
        port = listener.getsockname()[1]
        (root / 'known_hosts').write_text(f'[127.0.0.1]:{port} '+(root / 'host.pub').read_text())
        (root / 'ssh.conf').write_text(f"""Host autonomics-reconnect-fixture
  HostName 127.0.0.1
  Port {port}
  User {getpass.getuser()}
  IdentityFile {root}/client
  IdentitiesOnly yes
  IdentityAgent none
  UserKnownHostsFile {root}/known_hosts
  GlobalKnownHostsFile /dev/null
""")
        launcher = root / 'ssh'
        launcher.write_text('#!/bin/sh\nprintf "%s\\n" "$$" > '+shlex.quote(str(root / 'ssh.pid'))+
                            '\nexec '+shlex.quote(ssh)+' -F '+shlex.quote(str(root / 'ssh.conf'))+' "$@"\n')
        launcher.chmod(0o700)
        stop = threading.Event()
        children = []
        connections = []
        drop_request = root / 'drop-request'

        def accept():
            while not stop.is_set():
                if drop_request.exists():
                    drop_request.unlink()
                    for conn in connections:
                        with contextlib.suppress(OSError):
                            conn.shutdown(socket.SHUT_RDWR)
                        conn.close()
                    connections.clear()
                try:
                    conn, _ = listener.accept()
                except TimeoutError:
                    continue
                connections.append(conn)
                children.append(subprocess.Popen(
                    [sshd, '-ie', '-f', cfg], stdin=conn, stdout=conn, stderr=log
                ))
        worker = threading.Thread(target=accept, daemon=True)
        worker.start()
        env=os.environ | {'PATH':f'{root}:{os.environ["PATH"]}', 'AUTONOMICS_TEST_SSH_PID':str(root / 'ssh.pid'),
                          'AUTONOMICS_TEST_SSH_DROP':str(drop_request)}
        try:
            subprocess.run(['cargo','test','--locked','-p','gateway','--test','remote_hosts',
                            '--','--include-ignored','--test-threads=1'], env=env, check=True)
        except Exception:
            print((root / 'sshd.log').read_text()[-3000:])
            raise
        finally:
            stop.set()
            worker.join(2)
            for conn in connections:
                conn.close()
            for child in children:
                if child.poll() is None:
                    child.terminate()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    child.wait(2)
