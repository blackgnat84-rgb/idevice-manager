"""Run blocking work off the UI thread and report back through Qt signals."""

from __future__ import annotations

import logging
import threading
from collections.abc import Callable

from PyQt6.QtCore import QObject, pyqtSignal

log = logging.getLogger(__name__)


class BackgroundJob(QObject):
    """Runs ``work(job)`` on a thread.

    ``work`` may emit :attr:`progress` and :attr:`log`, and should watch
    :attr:`cancel_event`. Exactly one of :attr:`succeeded` or :attr:`failed`
    follows. Connect bound methods of QObjects, so Qt queues each call onto the
    UI thread, and keep a reference to the job until it ends.
    """

    progress = pyqtSignal(object)
    log = pyqtSignal(str)
    succeeded = pyqtSignal(object)
    failed = pyqtSignal(object)

    def __init__(self, work: Callable[[BackgroundJob], object]) -> None:
        super().__init__()
        self._work = work
        self.cancel_event = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def start(self) -> None:
        self._thread.start()

    def cancel(self) -> None:
        self.cancel_event.set()

    def join(self, timeout: float) -> None:
        self._thread.join(timeout)

    def _run(self) -> None:
        try:
            result = self._work(self)
        except Exception as exc:
            log.debug("background job failed", exc_info=True)
            self.failed.emit(exc)
        else:
            self.succeeded.emit(result)
