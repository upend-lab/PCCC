"""Shared, dependency-free visual system for the USB Mapper desktop windows."""
from __future__ import annotations

import ctypes
import tkinter as tk
from tkinter import ttk

C = {
    'bg': '#f3f5f9', 'surface': '#ffffff', 'border': '#e2e8f0',
    'text': '#17243b', 'muted': '#6b7890', 'accent': '#3264ef',
    'accent_soft': '#edf2ff', 'sidebar': '#111c31', 'success': '#148568',
    'danger': '#d64f5f', 'success_soft': '#eaf6f1', 'danger_soft': '#fff0f1',
}
FONT = 'Microsoft YaHei UI'


def style_window(window):
    """Use the same canvas and light native title bar for every window."""
    window.configure(background=C['bg'])
    # Cosmetic only: retain normal system title-bar controls and window behavior.
    def titlebar():
        try:
            hwnd = ctypes.windll.user32.GetParent(window.winfo_id())
            value = ctypes.c_int(0)
            ctypes.windll.dwmapi.DwmSetWindowAttribute(
                ctypes.c_void_p(hwnd), 20, ctypes.byref(value), ctypes.sizeof(value))
        except (AttributeError, OSError, tk.TclError):
            pass
    window.bind('<Map>', lambda event: titlebar() if event.widget == window else None, add='+')


def setup_theme(root):
    style = ttk.Style(root)
    style.theme_use('clam')
    root.option_add('*Font', (FONT, 10))
    root.option_add('*TCombobox*Listbox.font', (FONT, 10))
    root.option_add('*TCombobox*Listbox.background', C['surface'])
    root.option_add('*TCombobox*Listbox.foreground', C['text'])
    root.option_add('*TCombobox*Listbox.selectBackground', C['accent_soft'])
    root.option_add('*TCombobox*Listbox.selectForeground', C['accent'])
    style.configure('.', font=(FONT, 10), background=C['surface'], foreground=C['text'])
    style.configure('TFrame', background=C['surface'])
    style.configure('App.TFrame', background=C['bg'])
    style.configure('Soft.TFrame', background=C['accent_soft'])
    style.configure('TLabel', background=C['surface'], foreground=C['text'])
    style.configure('Title.TLabel', font=(FONT, 23, 'bold'))
    style.configure('Heading.TLabel', font=(FONT, 12, 'bold'))
    style.configure('Muted.TLabel', foreground=C['muted'])
    style.configure('Caption.TLabel', foreground=C['muted'], font=(FONT, 9))
    style.configure('App.TLabel', background=C['bg'], foreground=C['muted'])
    style.configure('TButton', padding=(14, 9), background=C['surface'], foreground=C['text'],
                    bordercolor=C['border'], lightcolor=C['surface'], darkcolor=C['surface'],
                    relief='flat', focusthickness=2, focuscolor=C['accent'])
    style.map('TButton', background=[('disabled', '#f1f3f7'), ('pressed', '#e5ebf7'), ('active', '#f1f4fa')],
              foreground=[('disabled', '#a2adbd')], bordercolor=[('focus', C['accent'])])
    for name, bg, fg, hover, pressed in (
        ('Primary', C['accent'], '#ffffff', '#4473f4', '#244fce'),
        ('Quiet', '#f2f5fa', '#4d607e', '#e7edf7', '#dce5f3'),
        ('Danger', C['danger_soft'], C['danger'], '#ffe1e6', '#ffd2d9'),
    ):
        key = name + '.TButton'
        style.configure(key, background=bg, foreground=fg, bordercolor=bg, lightcolor=bg, darkcolor=bg)
        style.map(key, background=[('disabled', '#edf0f5'), ('pressed', pressed), ('active', hover)],
                  foreground=[('disabled', '#a2adbd')],
                  bordercolor=[('focus', C['accent']), ('active', hover)])
    style.configure('TEntry', fieldbackground=C['surface'], foreground=C['text'],
                    bordercolor=C['border'], lightcolor=C['border'], darkcolor=C['border'], padding=8)
    style.map('TEntry', bordercolor=[('focus', C['accent'])])
    for name in ('TCombobox', 'TSpinbox'):
        style.configure(name, padding=(9, 7), fieldbackground=C['surface'], background='#f5f7fb',
                        foreground=C['text'], arrowcolor=C['muted'], bordercolor=C['border'],
                        lightcolor=C['border'], darkcolor=C['border'], arrowsize=13)
        style.map(name, fieldbackground=[('readonly', C['surface'])],
                  foreground=[('disabled', '#a2adbd'), ('readonly', C['text'])],
                  selectbackground=[('readonly', C['surface'])], selectforeground=[('readonly', C['text'])],
                  bordercolor=[('focus', C['accent']), ('active', '#bcc8dd')])
    style.configure('TCheckbutton', background=C['surface'], padding=(0, 4),
                    indicatorbackground=C['surface'], indicatorforeground=C['accent'])
    style.map('TCheckbutton', background=[('active', C['surface'])],
              indicatorbackground=[('selected', C['accent']), ('active', C['accent_soft'])],
              indicatorforeground=[('selected', '#ffffff')])
    style.configure('TLabelframe', background=C['surface'], bordercolor=C['border'], relief='solid')
    style.configure('TLabelframe.Label', background=C['surface'], foreground=C['text'], font=(FONT, 11, 'bold'))
    style.configure('TSeparator', background=C['border'])
    style.configure('Vertical.TScrollbar', background='#cbd4e2', troughcolor='#f5f7fa',
                    borderwidth=0, arrowsize=12, arrowcolor=C['muted'])
    style_window(root)
    return style
