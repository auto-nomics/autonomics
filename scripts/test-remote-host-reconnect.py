"""Run the gateway reconnect test against an isolated OpenSSH server on loopback."""

import contextlib
import json
import sys
import time
import getpass
import http.client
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
        subprocess.run(['cargo', 'build', '--locked', '-p', 'autonomics-executor'], check=True)
        metadata = json.loads(subprocess.check_output(['cargo', 'metadata', '--locked', '--no-deps', '--format-version', '1']))
        executable = pathlib.Path(metadata['target_directory']) / 'debug' / 'autonomics-executor'
        env=os.environ | {'PATH':f'{root}:{os.environ["PATH"]}', 'AUTONOMICS_TEST_SSH_PID':str(root / 'ssh.pid'),
                          'AUTONOMICS_TEST_SSH_DROP':str(drop_request), 'AUTONOMICS_TEST_EXECUTOR':str(executable)}
        try:
            if '--executor-only' in sys.argv:
                state = root / 'executor'
                config = root / 'executor.toml'
                config.write_text(
                    f'state_dir = {json.dumps(str(state))}\n'
                    f'[[workspaces]]\nid = "test"\nname = "Test"\nroot_path = {json.dumps(str(root))}\n'
                )
                with subprocess.Popen([executable, 'serve', '--config', config], stdout=subprocess.PIPE, text=True) as executor:
                    try:
                        identity = json.loads(executor.stdout.readline())
                        local_socket = root / 'forward.sock'

                        def tunnel():
                            return subprocess.Popen([
                                ssh, '-F', root / 'ssh.conf', '-NT', '-o', 'ExitOnForwardFailure=yes',
                                '-L', f'{local_socket}:{identity["socket"]}', 'autonomics-reconnect-fixture',
                            ])

                        def call(path, method='GET', body=None, expected=200):
                            stream = socket.socket(socket.AF_UNIX)
                            with stream:
                                stream.settimeout(2)
                                stream.connect(str(local_socket))
                                conn = http.client.HTTPConnection('localhost')
                                conn.sock = stream
                                headers = {'Content-Type': 'application/json'}
                                if path != '/v1/identity':
                                    headers['X-Autonomics-Boot'] = boot
                                    headers['X-Autonomics-Executor'] = identity['executor_id']
                                conn.request(method, path, body, headers)
                                response = conn.getresponse()
                                assert response.status == expected, (response.status, response.read())
                                return json.loads(response.read())

                        def wait_for_identity():
                            for _ in range(100):
                                try:
                                    return call('/v1/identity')
                                except OSError:
                                    time.sleep(0.05)
                            raise RuntimeError('SSH tunnel did not become ready')

                        first = tunnel()
                        second = None
                        try:
                            boot = wait_for_identity()['boot_id']
                            job = '/v1/jobs/65d8caf2-4c4a-4b79-a2d1-bf079c50afb9'
                            body = json.dumps({'workspace_id': 'test', 'argv': ['/bin/sh', '-c', 'printf run >> launches; printf start; sleep 2; printf end']})
                            call(job, 'PUT', body)
                            drop_request.touch()
                            first.wait(timeout=5)
                            local_socket.unlink(missing_ok=True)
                            second = tunnel()
                            assert wait_for_identity()['boot_id'] == boot
                            call(job, 'PUT', body)
                            for _ in range(100):
                                if call(job)['status'] == 'succeeded':
                                    break
                                time.sleep(0.05)
                            else:
                                raise RuntimeError('Task did not finish')
                            logs = call(job + '/logs?stream=stdout&offset=5')
                            assert bytes(logs['bytes']) == b'end', logs
                            assert (root / 'launches').read_text() == 'run'
                            call(job, 'PUT', json.dumps({'workspace_id': 'test', 'argv': ['/bin/true']}), expected=409)
                            actual_boot = boot
                            boot = 'stale'
                            call(job, expected=409)
                            boot = actual_boot
                            cancelled = '/v1/jobs/ab4665ca-30d6-4be3-a282-474161c7e4d0'
                            call(cancelled, 'PUT', json.dumps({'workspace_id': 'test', 'argv': ['/bin/sleep', '20']}))
                            call(cancelled + '/cancel', 'POST')
                            for _ in range(100):
                                if call(cancelled)['status'] == 'cancelled':
                                    break
                                time.sleep(0.05)
                            else:
                                raise RuntimeError('Task did not cancel')
                            interrupted = '/v1/jobs/c3a17053-af3a-49b2-a2c8-7efead49ec4a'
                            call(interrupted, 'PUT', json.dumps({'workspace_id': 'test', 'argv': ['/bin/sleep', '2']}))
                            for _ in range(100):
                                if call(interrupted)['status'] == 'running':
                                    break
                                time.sleep(0.01)
                            else:
                                raise RuntimeError('Task did not start')
                            executor.kill()
                            executor.wait(timeout=5)
                            with subprocess.Popen([executable, 'serve', '--config', config], stdout=subprocess.PIPE, text=True) as restarted:
                                try:
                                    assert json.loads(restarted.stdout.readline()) == identity
                                    restarted_boot = wait_for_identity()['boot_id']
                                    assert restarted_boot != boot
                                    boot = restarted_boot
                                    assert call(interrupted)['status'] == 'unknown'
                                    assert call(job)['status'] == 'succeeded'
                                finally:
                                    restarted.terminate()
                                    restarted.wait(timeout=5)
                            print('Executor job survived a real SSH disconnect and resumed log reads.')
                        finally:
                            for process in (first, second):
                                if process is not None and process.poll() is None:
                                    process.terminate()
                                    process.wait(timeout=5)
                    finally:
                        executor.terminate()
                        executor.wait(timeout=5)
            else:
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
