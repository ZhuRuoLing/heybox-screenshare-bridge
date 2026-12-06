#!/usr/bin/env python3
from time import monotonic

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk


def activate(app):
    window = Gtk.ApplicationWindow(application=app, title="Wayland Motion Source")
    window.set_default_size(640, 360)
    area = Gtk.DrawingArea()
    start = monotonic()

    def draw(_area, canvas, width, height):
        elapsed = monotonic() - start
        frame = int(elapsed * 20)
        canvas.set_source_rgb(0.07, 0.11, 0.18)
        canvas.paint()
        canvas.set_source_rgb(0.2, 0.8, 0.65)
        travel = max(width - 96, 1)
        canvas.rectangle((elapsed * 180) % travel, height * 0.53, 96, height * 0.25)
        canvas.fill()
        canvas.set_source_rgb(1, 1, 1)
        canvas.select_font_face("Sans")
        canvas.set_font_size(28)
        canvas.move_to(24, 56)
        canvas.show_text("Wayland Motion Source")
        canvas.move_to(24, 104)
        canvas.show_text(f"Tick {frame:06d}  /  {elapsed:07.2f} s")

    def tick():
        area.queue_draw()
        return GLib.SOURCE_CONTINUE

    def close(_window):
        GLib.source_remove(timer)
        return False

    area.set_draw_func(draw)
    window.set_child(area)
    timer = GLib.timeout_add(50, tick)
    window.connect("close-request", close)
    window.present()


def main():
    app = Gtk.Application(application_id="local.heybox.MotionSource")
    app.connect("activate", activate)
    return app.run()


if __name__ == "__main__":
    raise SystemExit(main())
