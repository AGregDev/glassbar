#!/usr/bin/env python3
"""A made-up controller for qa/vm.sh, plugged in through the kernel's uhid, where Bluetooth
controllers come in too: sixteen buttons, a d-pad and two sticks. Reads the names of the buttons
to press from a fifo, one on each line. Needs root."""
import os
import struct
import sys
import time

UHID_DESTROY, UHID_CREATE2, UHID_INPUT2 = 1, 11, 12
BLUETOOTH = 5
# Report: 16 buttons, the d-pad (0 to 7, 8 for none) with 4 empty bits, four axes of a byte.
DESCRIPTOR = bytes.fromhex(
    "05010905a101"
    "05091901291015002501750195108102"
    "05010939150025073500463b016514750495018142"
    "6500750495018103"
    "05010930093109320935150026ff0075089504" "8102"
    "c0"
)
BUTTONS = {"a": 1, "b": 2, "menu": 12, "guide": 13}
HAT = {"up": 0, "right": 2, "down": 4, "left": 6}


def report(buttons=0, hat=8):
    return struct.pack("<HB4B", buttons, hat, 128, 128, 128, 128)


def main():
    pad = os.open("/dev/uhid", os.O_RDWR)

    def send(kind, body):
        os.write(pad, struct.pack("<I", kind) + body)

    def show(data):
        send(UHID_INPUT2, struct.pack("<H", len(data)) + data)
        time.sleep(0.06)

    send(UHID_CREATE2, struct.pack("<128s64s64sHHIIII", b"Glassbar QA pad", b"", b"", len(DESCRIPTOR), BLUETOOTH, 0x1209, 0x0001, 1, 0) + DESCRIPTOR)
    time.sleep(0.5)
    show(report())
    # (Open for writing too, so that it stays open when a writer leaves.)
    with os.fdopen(os.open(sys.argv[1], os.O_RDWR)) as lines:
        for line in lines:
            name = line.strip()
            show(report(hat=HAT[name]) if name in HAT else report(buttons=1 << (BUTTONS[name] - 1)))
            show(report())


main()
