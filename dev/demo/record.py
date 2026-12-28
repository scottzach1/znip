#!/usr/bin/env python3
"""Records the animations of the README, in a headless river that nobody sees.

Usage: dev/demo/record.py drag|edit|copy|record OUTPUT.webp

Needs river, zbspwm, bspc, Chrome, awww, wlr-randr, grim, ffmpeg, unshare and Pillow, the
Adwaita cursors and the font Adwaita Sans, and a build of
znip with `cargo build --release --bins --examples`. CARGO_TARGET_DIR says where that is.
The mouse goes on only after each picture is taken, so it is smooth on any computer.
"""

import functools
import math
import os
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
BUILD = Path(os.environ.get("CARGO_TARGET_DIR", HERE.parents[1] / "target")) / "release"
WIDTH, HEIGHT = 1280, 720
RATE = 25
ADWAITA = Path("/usr/share/icons/Adwaita/cursors")


def wait_for(what, is_true):
    for _ in range(400):
        if is_true():
            return
        time.sleep(0.05)
    sys.exit(f"no {what}")


class Desktop:
    def __init__(self):
        self.dir = Path(tempfile.mkdtemp(prefix="znip-demo-"))
        self.children = []
        self.at = (900.0, 300.0)
        self.caption = None
        self.shape = "default"
        self.next = 0.0

    def begin(self, output):
        d = self.dir
        for name in ["config/zbspwm", "home"]:
            (d / name).mkdir(parents=True)
        self.write(
            "config/zbspwm/bspwmrc",
            "#!/bin/sh\nbspc config window_gap 12\nbspc config border_width 0\n"
            "bspc config split_ratio 0.58\n"
            "bspc rule -a znip-edit state=floating center=on\n",
        )
        self.write(
            "init",
            f"#!/bin/sh\nwlr-randr --output HEADLESS-1 --custom-mode {WIDTH}x{HEIGHT}\n"
            f'echo "$WAYLAND_DISPLAY" >{d}/display\nexec zbspwm\n',
        )
        self.hide_cursor()
        keep = ("PATH", "LANG")
        self.env = {name: os.environ[name] for name in keep if name in os.environ}
        self.env |= {
            "HOME": f"{d}/home",
            "SHELL": "/bin/sh",
            "XDG_RUNTIME_DIR": str(d),
            "XDG_CONFIG_HOME": f"{d}/config",
            "XCURSOR_PATH": f"{d}/cursors",
            "XCURSOR_THEME": "none",
            "LIBGL_ALWAYS_SOFTWARE": "1",
            # Neither the camera nor the sound of whoever runs this.
            "ZNIP_CAMERAS": f"{d}/cameras",
            "PULSE_SERVER": f"unix:{d}/none",
        }
        self.draw_camera()
        self.env["PATH"] = f"{d}/bin:{self.env['PATH']}"
        river = self.env | {
            "WLR_BACKENDS": "headless",
            "WLR_RENDERER": "pixman",
            "WLR_LIBINPUT_NO_DEVICES": "1",
        }
        self.start(["river", "-c", f"{d}/init"], env=river)
        wait_for("display", lambda: (d / "display").exists() and (d / "display").read_text())
        display = (d / "display").read_text().strip()
        self.env |= {
            "WAYLAND_DISPLAY": display,
            "BSPWM_SOCKET": f"{d}/zbspwm-{display}.sock",
        }
        wait_for("zbspwm", Path(self.env["BSPWM_SOCKET"]).exists)
        self.pointer = self.start(
            [BUILD / "examples/pointer"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        self.wallpaper()
        self.video = subprocess.Popen(
            ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24"]
            + ["-s", f"{WIDTH}x{HEIGHT}", "-r", str(RATE), "-i", "-", "-loop", "0"]
            + ["-c:v", "libwebp_anim", "-quality", "82", "-compression_level", "5", output],
            stdin=subprocess.PIPE,
        )

    def hide_cursor(self):
        """Without a screen the cursor becomes a part of every capture, also of those by
        znip. So it is not there, and drawn into the video afterwards."""
        folder = self.dir / "cursors/none/cursors"
        folder.mkdir(parents=True)
        head = struct.pack("<4s6I", b"Xcur", 16, 0x10000, 1, 0xFFFD0002, 24, 28)
        image = struct.pack("<10I", 36, 0xFFFD0002, 24, 1, 1, 1, 0, 0, 0, 0)
        for name in ADWAITA.iterdir():
            (folder / name.name).write_bytes(head + image)

    def draw_camera(self):
        """A camera that shows somebody who does not exist. They move their head a little."""
        for name in ["cameras/video0", "bin"]:
            (self.dir / name).mkdir(parents=True)
        self.write("cameras/video0/name", "Camera\n")
        self.write("cameras/video0/index", "0\n")
        # Larger at first, for smooth edges.
        size, large = (640, 480), (1920, 1440)
        room, person = Image.new("RGB", large, (236, 226, 208)), Image.new("RGBA", large)
        draw = ImageDraw.Draw(room)
        draw.rounded_rectangle((150, 130, 700, 760), 24, fill=(150, 196, 214))
        draw.rectangle((410, 130, 440, 760), fill=(236, 226, 208))
        draw.rectangle((1380, 420, 1920, 450), fill=(150, 108, 78))
        for left, top, colour in [(1450, 190, "#b5544d"), (1540, 230, "#4f7a6b"), (1630, 170, "#d9a441")]:
            draw.rectangle((left, top, left + 75, 420), fill=colour)
        draw = ImageDraw.Draw(person)
        skin, hair = (222, 168, 132), (62, 44, 40)
        draw.ellipse((640, 290, 1280, 1000), fill=hair)
        draw.rounded_rectangle((480, 1080, 1440, 1800), 260, fill=(74, 84, 150))
        draw.rounded_rectangle((850, 900, 1070, 1190), 100, fill=(204, 148, 114))
        draw.ellipse((700, 380, 1220, 1030), fill=skin)
        draw.pieslice((690, 330, 1230, 800), 180, 360, fill=hair)
        for x in (850, 1070):
            draw.ellipse((x - 26, 660, x + 26, 720), fill=(44, 34, 34))
        draw.arc((850, 740, 1070, 900), 20, 160, fill=(150, 70, 62), width=18)
        room.resize(size, Image.Resampling.LANCZOS).save(self.dir / "room.png")
        person.resize(size, Image.Resampling.LANCZOS).save(self.dir / "person.png")
        self.write(
            "bin/ffmpeg",
            f"""#!/bin/sh
PATH=${{PATH#*:}}
case "$*" in *v4l2*) ;; *) exec ffmpeg "$@" ;; esac
while [ "$1" != -i ]; do shift; done
shift 2
exec ffmpeg -v error -re -f lavfi -i "movie={self.dir}/room.png:loop=0,setpts=N/25/TB[room];\\
movie={self.dir}/person.png:loop=0,setpts=N/25/TB[person];\\
[room][person]overlay=x='14*sin(1.7*t)':y='6+5*sin(2.9*t)',fps=25" "$@"
""",
        )

    def write(self, name, text):
        (self.dir / name).write_text(text)
        (self.dir / name).chmod(0o755)

    def start(self, command, **options):
        options.setdefault("env", self.env)
        options.setdefault("stdout", subprocess.DEVNULL)
        log = open(self.dir / "log", "a")
        child = subprocess.Popen(
            [str(part) for part in command], stderr=log, start_new_session=True, **options
        )
        self.children.append(child)
        return child

    def wallpaper(self):
        small = Image.new("RGB", (32, 18))
        for x in range(32):
            for y in range(18):
                t = (x / 31 + y / 17) / 2
                ends = zip((66, 52, 140), (238, 128, 120))
                small.putpixel((x, y), tuple(int(a + (b - a) * t) for a, b in ends))
        small.resize((WIDTH, HEIGHT), Image.Resampling.BICUBIC).save(self.dir / "wall.png")
        self.start(["awww-daemon"])
        show = ["awww", "img", "--transition-type", "none", str(self.dir / "wall.png")]
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        wait_for("wallpaper", lambda: subprocess.run(show, env=self.env, **quiet).returncode == 0)

    def open(self, page):
        before = self.count()
        # Without a network, as nothing here needs one. The sandbox of Chrome cannot start in
        # there, and is not needed for pages of this repository.
        self.start(
            ["unshare", "-rn", "google-chrome-stable", "--no-sandbox", "--test-type"]
            + [f"--user-data-dir={self.dir}/chrome-{page}", "--ozone-platform=wayland"]
            + ["--no-first-run", "--disable-gpu", "--password-store=basic", f"--app=file://{HERE}/{page}.html"]
        )
        wait_for(page, lambda: self.count() > before)
        time.sleep(1)

    def bspc(self, *arguments):
        done = subprocess.run(["bspc", *arguments], env=self.env, capture_output=True, text=True)
        return done.stdout

    def count(self):
        return len(self.bspc("query", "-N", "-n", ".window").split())

    def znip(self, *arguments):
        return self.start([BUILD / "znip", *arguments])

    def do(self, action):
        self.pointer.stdin.write(f"{action}\n".encode())
        self.pointer.stdin.flush()
        self.pointer.stdout.read(1)

    def look(self):
        shot = subprocess.run(
            ["grim", "-t", "ppm", "-"], env=self.env, capture_output=True, check=True
        )
        return Image.frombytes("RGB", (WIDTH, HEIGHT), shot.stdout[-WIDTH * HEIGHT * 3 :])

    def stay(self, seconds):
        for _ in range(round(seconds * RATE)):
            # Not faster than it will be shown, as a recording has a clock.
            time.sleep(max(0, self.next - time.monotonic()))
            self.next = time.monotonic() + 1 / RATE
            picture = self.look()
            image, spot = cursor(self.shape)
            place = (round(self.at[0]) - spot[0], round(self.at[1]) - spot[1])
            picture.paste(image, place, image)
            if self.caption:
                draw_caption(picture, self.caption)
            self.video.stdin.write(picture.tobytes())

    def go(self, x, y, seconds=0.7):
        """Moves as a hand does, slower at both ends."""
        (from_x, from_y), steps = self.at, max(1, round(seconds * RATE))
        for step in range(1, steps + 1):
            t = (1 - math.cos(math.pi * step / steps)) / 2
            self.at = (from_x + (x - from_x) * t, from_y + (y - from_y) * t)
            self.do(f"over {round(self.at[0])} {round(self.at[1])} {WIDTH} {HEIGHT}")
            self.stay(1 / RATE)

    def click(self):
        self.do("press")
        self.stay(0.08)
        self.do("release")

    def drag(self, start, end):
        self.go(*start, 0.5)
        self.do("press")
        self.go(*end, 0.6)
        self.stay(0.15)
        self.do("release")
        self.stay(0.25)

    def end(self):
        self.video.stdin.close()
        self.video.wait()

    def close(self):
        for child in reversed(self.children):
            try:
                os.killpg(child.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        time.sleep(0.5)
        for child in self.children:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
        # Their numbers may belong to others from now on.
        self.children.clear()
        shutil.rmtree(self.dir, ignore_errors=True)


def draw_caption(picture, text):
    """What was pressed, at the top."""
    font = ImageFont.truetype("AdwaitaSans-Regular.ttf", 21)
    font.set_variation_by_axes([14, 600]) if len(font.get_variation_axes()) == 2 else None
    width = font.getlength(text) + 44
    left, top = (WIDTH - width) / 2, 26
    place = (left, top, left + width, top + 46)
    layer = Image.new("RGBA", picture.size)
    draw = ImageDraw.Draw(layer)
    draw.rounded_rectangle(place, 14, fill=(22, 24, 34, 235), outline=(255, 255, 255, 60))
    draw.text((WIDTH / 2, top + 23), text, font=font, fill="white", anchor="mm")
    picture.paste(layer, (0, 0), layer)


@functools.cache
def cursor(name, size=36):
    """A picture of a cursor, and where it points."""
    data = (ADWAITA / name).read_bytes()
    (count,) = struct.unpack_from("<I", data, 12)
    parts = [struct.unpack_from("<3I", data, 16 + 12 * part) for part in range(count)]
    images = [(abs(nominal - size), at) for kind, nominal, at in parts if kind == 0xFFFD0002]
    at = min(images)[1]
    width, height, x, y = struct.unpack_from("<4I", data, at + 16)
    # Its colours are already multiplied with how opaque they are.
    pixels = data[at + 36 : at + 36 + width * height * 4]
    image = Image.frombytes("RGBa", (width, height), pixels, "raw", "BGRa")
    return image.convert("RGBA"), (x, y)


# The card at the bottom left, and its buttons.
CARD = (136, 660)


def select(desktop, start, end):
    desktop.caption = "Super + Shift + S"
    desktop.znip("select")
    desktop.stay(0.4)
    desktop.shape = "crosshair"
    desktop.stay(0.9)
    desktop.go(*start)
    desktop.caption = None
    desktop.stay(0.2)
    desktop.do("press")
    desktop.go(*end, 1.1)
    desktop.stay(0.3)
    desktop.do("release")
    desktop.shape = "default"
    desktop.stay(0.9)


def drag(desktop):
    """Select a part of the screen, and drag its card into a chat."""
    desktop.open("report")
    desktop.open("chat")
    desktop.go(900, 330, 0.1)
    desktop.stay(0.6)
    select(desktop, (30, 205), (725, 508))
    desktop.go(*CARD, 0.9)
    desktop.stay(0.6)
    desktop.go(100, 690, 0.2)
    desktop.do("press")
    desktop.go(1010, 380, 1.4)
    desktop.stay(0.3)
    desktop.do("release")
    desktop.stay(3)


def edit(desktop):
    """Point at something, write, number, and hide addresses."""
    desktop.open("report")
    desktop.open("chat")
    desktop.go(900, 330, 0.1)
    desktop.znip("select")
    time.sleep(0.6)
    for action in ["over 30 205 1280 720", "press", "over 725 698 1280 720", "release"]:
        desktop.do(action)
        time.sleep(0.2)
    desktop.at = (725, 698)
    time.sleep(1)
    desktop.stay(0.5)
    desktop.go(236, 560, 0.8)
    desktop.stay(0.4)
    desktop.click()
    time.sleep(2)
    desktop.stay(0.6)
    # Its buttons are at y 96. The arrow is chosen already.
    desktop.drag((608, 180), (698, 220))
    desktop.go(468, 96, 0.6)
    desktop.click()
    desktop.go(478, 172, 0.5)
    desktop.click()
    for key in [48, 18, 31, 20, 57, 17, 18, 18, 37]:
        desktop.do(f"key {key}")
        desktop.stay(0.12)
    desktop.stay(0.3)
    desktop.go(532, 96, 0.6)
    desktop.click()
    for month in [378, 572, 769]:
        desktop.go(month, 285, 0.5)
        desktop.click()
    desktop.stay(0.3)
    desktop.go(597, 96, 0.6)
    desktop.click()
    desktop.drag((728, 496), (880, 562))
    desktop.stay(0.4)
    desktop.go(977, 96, 0.8)
    desktop.stay(0.2)
    desktop.click()
    desktop.stay(0.8)
    desktop.go(420, 640, 0.6)
    desktop.stay(2)


def copy(desktop):
    """Click two windows, and paste one of them."""
    for page in ["report", "chat", "notes"]:
        desktop.open(page)
    desktop.go(1000, 330, 0.1)
    desktop.stay(0.4)
    pick(desktop, 1000, 620)
    pick(desktop, 560, 420)
    desktop.go(107, 613, 0.8)
    desktop.stay(0.4)
    desktop.click()
    desktop.stay(0.5)
    desktop.go(960, 376, 0.8)
    desktop.click()
    desktop.stay(0.3)
    desktop.caption = "Ctrl + V"
    desktop.stay(0.4)
    desktop.do("control 47")
    desktop.stay(1)
    desktop.caption = None
    desktop.stay(2)


def pick(desktop, x, y):
    """Clicks a window, as `select` takes that whole."""
    desktop.caption = "Super + Shift + S"
    desktop.znip("select")
    desktop.stay(0.4)
    desktop.shape = "crosshair"
    desktop.stay(0.5)
    desktop.go(x, y, 0.8)
    desktop.caption = None
    desktop.stay(0.3)
    desktop.click()
    desktop.shape = "default"
    desktop.stay(0.8)


def record(desktop):
    """Record a part of the screen with a camera, move that, and stop."""
    desktop.open("report")
    desktop.open("chat")
    desktop.go(900, 330, 0.1)
    desktop.stay(0.4)
    desktop.caption = "Super + Shift + R"
    desktop.znip("record")
    desktop.stay(0.4)
    desktop.shape = "crosshair"
    desktop.stay(0.6)
    desktop.go(30, 205)
    desktop.caption = None
    desktop.do("press")
    desktop.go(725, 508, 0.9)
    desktop.stay(0.2)
    desktop.do("release")
    desktop.shape = "default"
    desktop.stay(0.6)
    # The switch of the camera on the bar, and the button to start.
    desktop.go(638, 646, 0.6)
    desktop.stay(0.2)
    desktop.click()
    desktop.stay(1)
    desktop.go(696, 646, 0.4)
    desktop.stay(0.2)
    desktop.click()
    desktop.stay(0.6)
    # From one bar of the chart to the next, and the camera out of the way.
    for place in [(150, 420), (330, 350), (540, 300)]:
        desktop.go(*place, 0.6)
        desktop.stay(0.3)
    desktop.go(640, 440, 0.5)
    desktop.shape = "grab"
    desktop.do("press")
    desktop.go(125, 300, 1)
    desktop.do("release")
    desktop.stay(0.4)
    desktop.shape = "default"
    desktop.go(420, 534, 0.8)
    desktop.stay(0.4)
    desktop.click()
    desktop.stay(0.8)
    desktop.go(*CARD, 0.8)
    desktop.stay(2)


DEMOS = {"drag": drag, "edit": edit, "copy": copy, "record": record}


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in DEMOS:
        sys.exit(__doc__)
    name, output = sys.argv[1:]
    desktop = Desktop()
    try:
        desktop.begin(output)
        DEMOS[name](desktop)
        desktop.end()
    finally:
        desktop.close()


main()
