#!/usr/bin/env python3
"""Windows optical test target for XInput or direct touch. No hook or input injection."""

import argparse
import ctypes
import sys

# The centre of the captured desktop is also the centre of a normally letterboxed stream.
# Each tile is 10% of the desktop width. The Android reader samples only the middle of each.
IDLE = ("#00e8e8", "#ffffff", "#000000", "#000000", "#ef00ef")
PRESSED = (*IDLE[:2], "#ffffff", *IDLE[3:])
A = 0x1000


class XState(ctypes.Structure):
    _fields_ = [("packet", ctypes.c_uint32), ("buttons", ctypes.c_uint16),
                ("triggers", ctypes.c_uint8 * 2), ("sticks", ctypes.c_int16 * 4)]


class Response:
    """Require neutral after focus or connection loss, never count a held button twice."""
    def __init__(self):
        self.down = None
        self.presses = 0

    def update(self, buttons):
        if buttons is None:
            self.down = None
            return None
        pressed = bool(buttons & A)
        if pressed and self.down is None:
            return None
        if pressed and self.down is False:
            self.presses += 1
        self.down = pressed
        return PRESSED if pressed else IDLE


def run(slot):
    import tkinter as tk

    xinput = ctypes.WinDLL("xinput1_4.dll", winmode=0x00000800).XInputGetState
    xinput.argtypes = (ctypes.c_uint32, ctypes.POINTER(XState))
    xinput.restype = ctypes.c_uint32
    state, response = XState(), Response()
    window = tk.Tk()
    window.title("Lunet · XInput response")
    window.attributes("-fullscreen", True)
    window.configure(bg="#10151b", cursor="none")
    window.bind("<Escape>", lambda _: window.destroy())
    canvas = tk.Canvas(window, bg="#10151b", highlightthickness=0)
    canvas.pack(fill="both", expand=True)
    previous = None

    def poll():
        nonlocal previous
        focused = window.focus_displayof() is not None
        connected = focused and xinput(slot, ctypes.byref(state)) == 0
        tiles = response.update(state.buttons if connected else None)
        width, height = canvas.winfo_width(), canvas.winfo_height()
        current = width, height, tiles, connected, focused
        if current != previous:
            previous = current
            canvas.delete("all")
            if tiles:
                for i, colour in enumerate(tiles):
                    left = width * (0.25 + i * 0.10)
                    canvas.create_rectangle(left, height * 0.41, left + width * 0.10,
                                            height * 0.59, fill=colour, outline="")
            note = ("Click to focus" if not focused else "Connect the selected gamepad" if not connected
                    else "Release A" if tiles is None else "Press A, then release")
            canvas.create_text(width / 2, height * 0.27, text=note,
                               font=("Segoe UI", 22, "bold"), fill="#f4f7fb")
            canvas.create_text(width / 2, height * 0.74,
                               text=f"XInput {slot}     /     {response.presses} presses     /     Esc to exit",
                               font=("Segoe UI", 14), fill="#a8bacc")
        window.after(4, poll)

    window.after_idle(poll)
    window.mainloop()
    print(f"XInput press edges observed: {response.presses}")


def run_touch():
    """The Android test taps the white tile at 40% of the desktop, away from centre."""
    import tkinter as tk

    window = tk.Tk()
    window.title("Lunet · Direct touch")
    window.overrideredirect(True)
    window.attributes("-topmost", True)
    width, height = window.winfo_screenwidth(), window.winfo_screenheight()
    window.geometry(f"{width // 2}x{height // 5}+{width // 4}+{height * 2 // 5}")
    canvas = tk.Canvas(window, highlightthickness=0)
    canvas.pack(fill="both", expand=True)
    tiles = [canvas.create_rectangle(i * width / 10, 0, (i + 1) * width / 10, height / 5,
                                     outline="", fill=colour) for i, colour in enumerate(IDLE)]
    hit = False

    def click(event):
        nonlocal hit
        x, y = event.x_root / width, event.y_root / height
        print(f"Direct touch at {x:.4f}, {y:.4f}", flush=True)
        if abs(x - 0.4) <= 0.005 and abs(y - 0.5) <= 0.005:
            hit = True
            canvas.itemconfigure(tiles[2], fill=PRESSED[2])
            window.after(1800, window.destroy)

    canvas.bind("<ButtonRelease-1>", click)
    window.bind("<Escape>", lambda _: window.destroy())
    window.after(45000, window.destroy)
    window.mainloop()
    if not hit:
        raise SystemExit("No direct touch at the expected position")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--slot", type=int, choices=range(4), default=0)
    parser.add_argument("--touch", action="store_true", help="Verify a direct tap on the primary display")
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Use the Windows PC that is being streamed.")
    if args.touch:
        run_touch()
    else:
        run(args.slot)


if __name__ == "__main__":
    main()
