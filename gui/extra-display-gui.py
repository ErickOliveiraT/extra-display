#!/usr/bin/env python3
"""Extra Display — janela para iniciar/parar o servidor e ver o estado da conexão."""
import os
import re
import shutil
import signal
import sys

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gio, GLib, Gtk  # noqa: E402

APP_ID = "dev.extradisplay.Server"
HERE = os.path.dirname(os.path.realpath(__file__))


def find_server():
    cands = [
        os.environ.get("EXTRA_DISPLAY_SERVER", ""),
        os.path.join(HERE, "extra-display-server"),
        os.path.join(HERE, "..", "target", "release", "server"),
        os.path.join(HERE, "..", "target", "debug", "server"),
        shutil.which("extra-display-server") or "",
    ]
    for c in cands:
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return os.path.realpath(c)
    return None


class Window(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="Extra Display", default_width=460, default_height=560)
        self.proc = None
        self.stopping = False
        self.usb_ok = None
        self.resolution = ""

        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        self.set_content(toolbar)

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12, margin_bottom=12, margin_start=12, margin_end=12)
        toolbar.set_content(box)

        self.page = Adw.StatusPage(vexpand=True)
        box.append(self.page)

        self.button = Gtk.Button(halign=Gtk.Align.CENTER, width_request=200)
        self.button.add_css_class("pill")
        self.button.connect("clicked", self.on_toggle)
        box.append(self.button)

        self.usb_label = Gtk.Label(css_classes=["dim-label"], wrap=True, justify=Gtk.Justification.CENTER)
        box.append(self.usb_label)

        exp = Gtk.Expander(label="Detalhes")
        self.buf = Gtk.TextBuffer()
        tv = Gtk.TextView(buffer=self.buf, editable=False, monospace=True, wrap_mode=Gtk.WrapMode.WORD_CHAR,
                          top_margin=6, bottom_margin=6, left_margin=6, right_margin=6)
        self.scroll = Gtk.ScrolledWindow(min_content_height=140, child=tv)
        self.scroll.add_css_class("card")
        exp.set_child(self.scroll)
        box.append(exp)

        self.connect("close-request", self.on_close)
        self.server_path = find_server()
        if not self.server_path:
            self.set_state("error", "Servidor não encontrado",
                           "Compile com `cargo build --release` ou use o install.sh.")
            self.button.set_sensitive(False)
        else:
            self.set_state("stopped")

    # ---- estado ------------------------------------------------------------------------------
    def set_state(self, st, title=None, desc=None):
        self.state = st
        icons = {
            "stopped": ("media-playback-stop-symbolic", "Parado", "Clique em Iniciar para usar o tablet como monitor extra."),
            "starting": ("content-loading-symbolic", "Iniciando…", ""),
            "waiting": ("phone-symbolic", "Aguardando o tablet",
                        "Conecte o tablet por USB (com a depuração USB ativa) e abra o app Extra Display."),
            "connecting": ("network-transmit-receive-symbolic", "Tablet conectando…", ""),
            "streaming": ("video-display-symbolic", "Transmitindo", ""),
            "recovering": ("view-refresh-symbolic", "Recuperando a captura…",
                           "A configuração dos monitores mudou; reiniciando a captura."),
            "error": ("dialog-error-symbolic", "Erro", ""),
        }
        icon, t, d = icons.get(st, icons["error"])
        self.page.set_icon_name(icon)
        self.page.set_title(title or t)
        if st == "streaming" and self.resolution:
            d = f"Monitor virtual {self.resolution}. Ajuste a posição em Configurações → Telas."
        self.page.set_description(desc if desc is not None else d)
        running = st not in ("stopped", "error")
        self.button.set_label("Parar" if running else "Iniciar")
        for c in ("suggested-action", "destructive-action"):
            self.button.remove_css_class(c)
        self.button.add_css_class("destructive-action" if running else "suggested-action")
        self.button.set_sensitive(self.server_path is not None and st != "starting" and not self.stopping)
        self.update_usb()

    def update_usb(self):
        if self.proc is None or self.usb_ok is None:
            self.usb_label.set_label("")
        elif self.usb_ok:
            self.usb_label.set_label("USB: tablet detectado")
        else:
            self.usb_label.set_label("USB: nenhum tablet detectado")

    def log(self, text):
        self.buf.insert(self.buf.get_end_iter(), text + "\n")
        adj = self.scroll.get_vadjustment()
        GLib.idle_add(lambda: adj.set_value(adj.get_upper()))

    # ---- processo ----------------------------------------------------------------------------
    def on_toggle(self, _b):
        if self.proc is None:
            self.start()
        else:
            self.stop()

    def start(self):
        self.buf.set_text("")
        self.usb_ok = None
        self.resolution = ""
        self.stopping = False
        self.set_state("starting")
        flags = Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_MERGE
        try:
            self.proc = Gio.Subprocess.new([self.server_path], flags)
        except GLib.Error as e:
            self.proc = None
            self.set_state("error", "Não foi possível iniciar", e.message)
            return
        self.stream = Gio.DataInputStream.new(self.proc.get_stdout_pipe())
        self.read_line()
        self.proc.wait_async(None, self.on_exit)

    def read_line(self):
        self.stream.read_line_async(GLib.PRIORITY_DEFAULT, None, self.on_line)

    def on_line(self, stream, res):
        try:
            line, _ = stream.read_line_finish_utf8(res)
        except GLib.Error:
            return
        if line is None:
            return
        self.handle_line(line)
        self.read_line()

    def handle_line(self, line):
        if line.startswith("gst:"):
            return  # estatística a cada 2 s; ruído demais para o log
        self.log(line)
        if self.stopping:
            return
        if line.startswith("aguardando cliente"):
            self.set_state("waiting")
        elif line.startswith("usb: tablet conectado"):
            self.usb_ok = True; self.update_usb()
        elif line.startswith("usb: nenhum tablet"):
            self.usb_ok = False; self.update_usb()
        elif line.startswith("conexão de"):
            self.set_state("connecting")
        elif line.startswith("cliente:"):
            m = re.search(r"(\d+x\d+)", line)
            self.resolution = m.group(1) if m else ""
        elif line.startswith("monitor virtual criado"):
            self.set_state("streaming")
        elif line.startswith("sem vídeo"):
            self.set_state("recovering")
        elif line.startswith("monitor virtual removido") or line.startswith("sessão encerrada"):
            self.resolution = ""
            self.set_state("waiting")
        elif "Address already in use" in line:
            self.set_state("error", "Porta 38500 em uso", "Outro servidor Extra Display já está rodando.")

    def on_exit(self, proc, res):
        try:
            proc.wait_finish(res)
        except GLib.Error:
            pass
        code = proc.get_exit_status() if proc.get_if_exited() else -1
        was_stopping = self.stopping
        self.proc = None
        self.stopping = False
        if was_stopping or code == 0:
            self.set_state("stopped")
        elif self.state != "error":
            self.set_state("error", "O servidor parou inesperadamente", f"Código de saída {code}. Veja os detalhes abaixo.")
        else:
            self.set_state("error", self.page.get_title(), self.page.get_description())
        self.update_usb()

    def stop(self):
        if self.proc is None or self.stopping:
            return
        self.stopping = True
        self.button.set_sensitive(False)
        self.page.set_title("Parando…")
        self.proc.send_signal(signal.SIGTERM)  # encerra a sessão limpa (remove o monitor virtual)
        proc = self.proc

        def force():
            if self.proc is proc:
                proc.force_exit()
            return False
        GLib.timeout_add_seconds(5, force)

    def on_close(self, *_):
        if self.proc is not None:
            self.proc.send_signal(signal.SIGTERM)
            try:
                self.proc.wait(None)  # espera a limpeza (curta)
            except GLib.Error:
                pass
        return False


class App(Adw.Application):
    def __init__(self):
        super().__init__(application_id=APP_ID)

    def do_activate(self):
        win = self.props.active_window or Window(self)
        win.present()


if __name__ == "__main__":
    sys.exit(App().run(sys.argv))
