"""Turn idevicerestore output into restore stages.

With ``-P`` it prints ``progress: <step> <fraction>`` and flushes at once. The step
numbers are the ``RESTORE_STEP_*`` values in idevicerestore.h.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

_PROGRESS = re.compile(r"^progress: (\d+) ([\d.]+)$")
# For example "Creating filesystem (12)", printed as each operation starts.
_OPERATION = re.compile(r"([A-Z][^:()]*) \(\d+\)$")

# Name and share of the overall bar. The shares are rough guesses at duration.
_STEPS = (
    ("Detecting device", 0.03),
    ("Preparing and sending boot files", 0.17),
    ("Restoring filesystem", 0.50),
    ("Verifying filesystem", 0.12),
    ("Flashing firmware (NOR)", 0.08),
    ("Updating baseband", 0.07),
    ("Finishing", 0.03),
)
_PREPARE = 1
# Reached once the device has been told to boot the restore ramdisk.
_LEAVING_RECOVERY = 0.9


@dataclass(frozen=True)
class RestoreProgress:
    stage: str
    fraction: float  # of the whole restore
    critical: bool  # stopping now could leave the device half written


class RestoreLogParser:
    def __init__(self) -> None:
        self._stage = _STEPS[0][0]
        self._fraction = 0.0
        self._critical = False

    def feed(self, line: str) -> RestoreProgress | None:
        """Return the new state if ``line`` changed it."""
        before = (self._stage, self._fraction, self._critical)
        if match := _PROGRESS.match(line):
            step, value = int(match[1]), min(1.0, float(match[2]))
            if step < len(_STEPS):
                self._stage, share = _STEPS[step]
                done = sum(s for _, s in _STEPS[:step]) + share * value
                self._fraction = max(self._fraction, min(1.0, done))
            if step > _PREPARE or (step == _PREPARE and value >= _LEAVING_RECOVERY):
                self._critical = True
        elif match := _OPERATION.search(line):
            self._stage = match[1]
            self._critical = True  # operations only run in restore mode
        if (self._stage, self._fraction, self._critical) == before:
            return None
        return RestoreProgress(self._stage, self._fraction, self._critical)


def is_progress_line(line: str) -> bool:
    return _PROGRESS.match(line) is not None
