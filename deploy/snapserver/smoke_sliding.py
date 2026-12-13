"""Check Spotify timing with the real local file player, FLAC encoder and Snapserver."""

import argparse
import contextlib
import json
import math
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import time

from smoke_snapserver import private_port


HEADER = struct.Struct('<HHHiiiiI')
CODEC, AUDIO, HELLO = 1, 2, 5


def make_track(directory, frequency):
    samples = b''.join(struct.pack('<hh', *([int(450 * math.sin(2 * math.pi * frequency * index / 44100))] * 2))
                       for index in range(882))
    subprocess.run(['flac', '--silent', '--force-raw-format', '--endian=little', '--sign=signed',
                    '--channels=2', '--bps=16', '--sample-rate=44100', '-T', 'ARTIST=Syren',
                    '-T', 'ALBUM=Test', '-T', f'TITLE={frequency}', '-o', directory / f'{frequency}.flac', '-'],
                   input=samples * 1500, check=True)


def read_message(connection):
    header = connection.recv(HEADER.size, socket.MSG_WAITALL)
    kind, *_, length = HEADER.unpack(header)
    payload = connection.recv(length, socket.MSG_WAITALL)
    assert len(payload) == length
    return kind, payload


def subscribe(port, name):
    connection = socket.create_connection(('127.0.0.1', port), timeout=3)
    hello = json.dumps(dict(ID=name, HostName=name, ClientName='Snapclient', Instance=1, Version='0.35.0',
                            MAC='00:00:00:00:00:00', Arch='test', OS='Linux', SnapStreamProtocolVersion=2)).encode()
    connection.sendall(HEADER.pack(HELLO, 1, 0, 0, 0, 0, 0, len(hello) + 4) + struct.pack('<I', len(hello)) + hello)
    while read_message(connection)[0] != CODEC:
        pass
    return connection


def presentation(payload, target):
    seconds, microseconds = struct.unpack_from('<ii', payload)
    return seconds + microseconds / 1e6 + target / 1000


def command(player, name):
    started = time.monotonic()
    player.stdin.write(name + '\n')
    player.stdin.flush()
    assert player.stdout.readline().strip() == name
    return started


def expect_reset(connection, started):
    while read_message(connection)[0] != CODEC:
        assert time.monotonic() - started < .25, 'Old track continued after command'
    assert time.monotonic() - started < .25, 'Queue reset arrived late'


def expect_start(connection, target, started):
    kind, payload = read_message(connection)
    assert kind == AUDIO
    delay = presentation(payload, target) - started
    assert 0 < delay < .25, f'First sample scheduled after {delay} seconds'
    assert time.monotonic() - started < .25, 'First sample sent late'
    return delay


def verify(player, port, target):
    with subscribe(port, 'first') as client:
        play = expect_start(client, target, command(player, '400'))
        command(player, 'preload')
        # Observe the window grow before issuing a command against the full queue.
        deadline = time.monotonic() + 6
        while True:
            kind, payload = read_message(client)
            assert kind == AUDIO
            lead = presentation(payload, target) - time.monotonic()
            assert lead < target / 1000 + .05
            if lead > target / 1000 - .15:
                break
            assert time.monotonic() < deadline, 'Window did not fill'
        with subscribe(port, 'late') as late:
            kind, payload = read_message(late)
            assert kind == AUDIO
            assert abs(presentation(payload, target) - time.monotonic()) < .25, 'Late speaker missed the queue'
        started = command(player, '800')
        expect_reset(client, started)
        skip = expect_start(client, target, started)
        time.sleep(.45)
        expect_reset(client, command(player, 'pause'))
        time.sleep(.35)
        resume = expect_start(client, target, command(player, 'play'))
        time.sleep(.2)
        started = command(player, 'seek')
        expect_reset(client, started)
        seek = expect_start(client, target, started)
        print(dict(play=play, skip=skip, resume=resume, seek=seek, lead=lead))


def stop(process):
    process.terminate()
    process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--server', required=True)
    parser.add_argument('--player', required=True)
    arguments = parser.parse_args()
    target = 2000
    with tempfile.TemporaryDirectory() as temporary, contextlib.ExitStack() as cleanup:
        directory = Path(temporary)
        for frequency in (400, 800):
            make_track(directory, frequency)
        pipe = directory / 'audio.fifo'
        port = private_port()
        configuration = directory / 'snapserver.conf'
        configuration.write_text(f"""[http]
enabled=false
[tcp]
enabled=false
[stream]
bind_to_address=127.0.0.1
port={port}
buffer={target}
source=pipe://{pipe}?name=spotify&sampleformat=44100:16:2&codec=flac&sliding=true
[streaming_client]
initial_volume=100
""")
        server = subprocess.Popen([arguments.server, '--config', configuration, f'--server.datadir={directory}'])
        cleanup.callback(stop, server)
        deadline = time.monotonic() + 5
        while not pipe.exists():
            assert server.poll() is None and time.monotonic() < deadline
            time.sleep(.02)
        player = subprocess.Popen([arguments.player, pipe, directory], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  text=True, env=dict(os.environ, SYREN_SPOTIFY_BUFFER_MS=str(target)))
        cleanup.callback(stop, player)
        assert player.stdout.readline().strip() == 'ready'
        verify(player, port, target)


if __name__ == '__main__':
    main()
