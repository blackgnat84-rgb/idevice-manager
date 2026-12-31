import os
import sys
import threading
import time

import pytest

from idevice_manager.core.process import (
    CriticalSectionError,
    LineSplitter,
    ProcessError,
    ProcessManager,
)

posix_only = pytest.mark.skipif(os.name == "nt", reason="POSIX signals")


def py(code):
    return [sys.executable, "-u", "-c", code]


def alive(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[0] != "Z"
    except FileNotFoundError:
        return False


@pytest.fixture
def manager():
    m = ProcessManager()
    yield m
    for p in m.active:
        p.cancel(force=True)


def test_splitter_handles_cr_and_split_utf8():
    s = LineSplitter()
    data = "10%\r20%\r\nd\u00e9j\u00e0\nend".encode()
    lines = [x for b in data for x in s.feed(bytes([b]))] + s.feed(b"", final=True)
    assert lines == ["10%", "20%", "d\u00e9j\u00e0", "end"]


def test_streams_and_exit_code(manager):
    r = manager.run(py("import sys; print('out'); print('bad', file=sys.stderr); sys.exit(3)"))
    assert (r.returncode, r.stdout, r.stderr) == (3, ("out",), ("bad",))
    with pytest.raises(ProcessError, match="code 3: bad"):
        r.check()


def test_carriage_return_progress_arrives_live(manager):
    seen = threading.Event()
    code = "import sys,time; sys.stdout.write('50%\\r'); sys.stdout.flush(); time.sleep(30)"
    p = manager.start(py(code), on_line=lambda s, line: seen.set())
    assert seen.wait(5) and p.running


def test_large_output_on_both_pipes_does_not_deadlock(manager):
    code = "import sys\nfor i in range(50000): print(i); print(i, file=sys.stderr)"
    r = manager.run(py(code), timeout=30, max_lines=10)
    assert r.ok and r.stdout[-1] == r.stderr[-1] == "49999" and len(r.stdout) == 10


def test_start_does_not_block_and_prompt_gets_eof(manager):
    begin = time.monotonic()
    p = manager.start(py("import time; time.sleep(30)"))
    assert time.monotonic() - begin < 1 and p.running
    assert "EOFError" in manager.run(py("input('Continue? ')"), timeout=10).stderr[-1]


def test_timeout(manager):
    r = manager.run(py("import time; time.sleep(30)"), timeout=0.3)
    assert r.timed_out and not r.cancelled and not r.ok


def test_shared_cancel_event(manager):
    event = threading.Event()
    p = manager.start(py("import time; time.sleep(30)"), cancel_event=event)
    event.set()
    assert p.wait(5).cancelled


@posix_only
def test_escalates_when_sigterm_is_ignored(manager):
    ready = threading.Event()
    code = (
        "import signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN);"
        "print('ready'); time.sleep(30)"
    )
    p = manager.start(py(code), grace=0.3, on_line=lambda *a: ready.set())
    assert ready.wait(5)
    p.cancel()
    assert p.wait(5).returncode == -9


@posix_only
def test_cancel_stops_grandchildren(manager):
    pids = []
    ready = threading.Event()
    code = "import subprocess; c=subprocess.Popen(['sleep','30']); print(c.pid); c.wait()"
    p = manager.start(py(code), on_line=lambda s, x: (pids.append(int(x)), ready.set()))
    assert ready.wait(5)
    p.cancel()
    p.wait(5)
    time.sleep(0.2)
    assert not alive(pids[0])


@posix_only
def test_orphan_holding_pipe_does_not_hang(manager):
    r = manager.run(py("import subprocess; subprocess.Popen(['sleep','30'])"), timeout=10)
    assert r.ok


def test_critical_process_resists_cancel_timeout_and_shutdown(manager):
    event = threading.Event()
    p = manager.start(
        py("import time; time.sleep(30)"), critical=True, timeout=0.1, cancel_event=event
    )
    event.set()
    with pytest.raises(CriticalSectionError):
        p.cancel()
    time.sleep(0.4)
    assert manager.shutdown(1) == [p] and p.running
    with pytest.raises(RuntimeError, match="shut down"):
        manager.start(py("pass"))
    p.cancel(force=True)
    assert p.wait(5).cancelled


def test_callback_errors_do_not_break_the_reader(manager):
    def broken(*_):
        raise ValueError("boom")

    assert manager.run(py("print(1); print(2)"), on_line=broken).stdout == ("1", "2")


def test_missing_binary_raises(manager):
    with pytest.raises(FileNotFoundError):
        manager.start(["definitely-not-a-tool"])
    assert manager.active == []
