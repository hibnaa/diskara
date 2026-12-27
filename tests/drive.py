"""Drive a Diskara window with posted messages and UI Automation.

Works without stealing focus or the pointer. Requires pywinauto and Pillow."""
import ctypes
import subprocess
from contextlib import contextmanager
from pathlib import Path
from time import monotonic, sleep

import win32con
import win32gui
import win32ui
from PIL import Image
from pywinauto import Application

NAMED = {"enter": 0x0D, "escape": 0x1B, "down": 0x28, "up": 0x26, "left": 0x25, "right": 0x27,
         "end": 0x23, "home": 0x24, "f5": 0x74, "tab": 0x09, "menu": 0x5D, "pagedown": 0x22}


class Window:
    def __init__(self, binary, data, *args):
        command = [str(Path(binary).resolve()), "--data", str(data), *map(str, args)]
        self.started = monotonic()
        self.process = subprocess.Popen(command)
        app = Application(backend="uia").connect(process=self.process.pid, timeout=20)
        self.window = app.window(title="Diskara")
        self.window.wait("visible", timeout=20)
        self.handle = self.window.wrapper_object().handle

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()

    def close(self):
        win32gui.PostMessage(self.handle, win32con.WM_CLOSE, 0, 0)
        assert self.process.wait(timeout=20) == 0

    def texts(self, kind=None):
        return [c.window_text() for c in self.window.descendants(control_type=kind)]

    def wait(self, predicate, what, timeout=15, kind=None):
        """Wait for a control text and return it."""
        end = monotonic() + timeout
        while monotonic() < end:
            try:
                texts = self.texts(kind)
            except Exception:  # the tree changed while it was read
                texts = []
            for text in texts:
                if predicate(text):
                    return text
            sleep(0.05)
        raise AssertionError(f"no {what} in {texts}")

    def button(self, name, kind="Button", timeout=5):
        """Find a control. New ones reach UI Automation shortly after they are drawn."""
        end = monotonic() + timeout
        while True:
            found = [(c.window_text(), c) for c in self.window.descendants(control_type=kind)]
            # An exact name wins over a longer one.
            for matches in (str.__eq__, str.startswith):
                for text, control in found:
                    if matches(text, name):
                        return control
            assert monotonic() < end, f"no {kind} {name} in {[text for text, _ in found]}"
            sleep(0.05)

    def wait_for(self, name, kind, ending=""):
        text = self.wait(lambda s: s.startswith(name) and s.endswith(ending), name, kind=kind)
        return self.button(text, kind)

    def choose_folder(self, path):
        """Answer the folder dialog. Returns False after canceling one that is not
        the dialog of Windows, because other programs can replace it."""
        end = monotonic() + 15
        while (handle := win32gui.GetWindow(self.handle, 6)) in (0, self.handle):  # GW_ENABLEDPOPUP
            assert monotonic() < end, "no dialog owned by the window"
            sleep(0.05)
        assert not win32gui.IsWindowEnabled(self.handle), "the dialog is not modal"
        if standard := win32gui.GetClassName(handle) == "#32770":
            dialog = Application(backend="uia").connect(handle=handle).window(handle=handle)
            dialog.wait("ready", timeout=15)
            field = dialog.child_window(auto_id="1152", control_type="Edit")
            field.iface_value.SetValue(str(path))
            dialog.child_window(auto_id="1", control_type="Button").invoke()
        else:
            print("Folder dialog replaced by", win32gui.GetClassName(handle))
            sleep(1)
            win32gui.PostMessage(handle, win32con.WM_CLOSE, 0, 0)
        while not win32gui.IsWindowEnabled(self.handle):
            assert monotonic() < end + 15, "the window stays disabled"
            sleep(0.05)
        return standard

    def press(self, name, kind="Button"):
        control = self.button(name, kind)
        control.toggle() if kind == "CheckBox" else control.invoke()

    def go(self, page):
        self.click(self.button(page, "TabItem"))

    def click(self, control, x=None, right=False, times=1):
        r = control.rectangle()
        at = (r.left + x if x is not None else (r.left + r.right) // 2, (r.top + r.bottom) // 2)
        self.click_at(*win32gui.ScreenToClient(self.handle, at), right=right, times=times)

    @contextmanager
    def together(self):
        """Post several messages before the program sees the first one. Windows adds one
        that the pointer left, because the real one is elsewhere, and a press after it
        would hit nothing."""
        process = int(self.process._handle)
        ctypes.windll.ntdll.NtSuspendProcess(process)
        try:
            yield
        finally:
            ctypes.windll.ntdll.NtResumeProcess(process)

    def point(self, x, y):
        """A move to the last position is ignored, so come from the next pixel."""
        for x in (x + 1, x):
            win32gui.PostMessage(self.handle, win32con.WM_MOUSEMOVE, 0, (y << 16) | (x & 0xFFFF))

    def click_at(self, x, y, right=False, times=1):
        where = (y << 16) | (x & 0xFFFF)
        down, up = ((win32con.WM_RBUTTONDOWN, win32con.WM_RBUTTONUP) if right
                    else (win32con.WM_LBUTTONDOWN, win32con.WM_LBUTTONUP))
        for _ in range(times):
            with self.together():
                self.point(x, y)
                win32gui.PostMessage(self.handle, down, 1, where)
                win32gui.PostMessage(self.handle, up, 0, where)

    def drag(self, control, dx):
        """Move the pointer in several steps with the primary button held."""
        r = control.rectangle()
        x, y = win32gui.ScreenToClient(self.handle, ((r.left + r.right) // 2, (r.top + r.bottom) // 2))

        def post(message, x, buttons):
            win32gui.PostMessage(self.handle, message, buttons, (y << 16) | (x & 0xFFFF))

        with self.together():
            self.point(x, y)
            post(win32con.WM_LBUTTONDOWN, x, 1)
            for i in range(1, 6):
                post(win32con.WM_MOUSEMOVE, x + dx * i // 5, 1)
            post(win32con.WM_LBUTTONUP, x + dx, 0)

    def until(self, condition, what, timeout=15):
        end = monotonic() + timeout
        while not condition():
            assert monotonic() < end, f"no {what}"
            sleep(0.05)

    def key(self, name):
        code = NAMED[name]
        scan = ctypes.windll.user32.MapVirtualKeyW(code, 0)
        extended = 1 << 24 if code in range(0x21, 0x29) or code == 0x5D else 0
        flags = 1 | scan << 16 | extended
        win32gui.PostMessage(self.handle, win32con.WM_KEYDOWN, code, flags)
        win32gui.PostMessage(self.handle, win32con.WM_KEYUP, code, flags | 0xC0000000)

    def type(self, field, text):
        """Set the text of the field with this accessible name prefix."""
        self.button(field, "Edit").iface_value.SetValue(text)

    def image(self, path):
        left, top, right, bottom = win32gui.GetClientRect(self.handle)
        w, h = right - left, bottom - top
        dc = win32gui.GetDC(self.handle)
        source = win32ui.CreateDCFromHandle(dc)
        memory = source.CreateCompatibleDC()
        bitmap = win32ui.CreateBitmap()
        bitmap.CreateCompatibleBitmap(source, w, h)
        memory.SelectObject(bitmap)
        # Client area only, including content composed by the GPU.
        ctypes.windll.user32.PrintWindow(self.handle, memory.GetSafeHdc(), 3)
        image = Image.frombuffer("RGB", (w, h), bitmap.GetBitmapBits(True), "raw", "BGRX", 0, 1)
        image.save(path)
        win32gui.DeleteObject(bitmap.GetHandle())
        memory.DeleteDC()
        source.DeleteDC()
        win32gui.ReleaseDC(self.handle, dc)
        return image
