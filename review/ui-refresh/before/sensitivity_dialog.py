"""Tk calibration form. No hooks, device I/O or game settings are changed here."""
from __future__ import annotations

import tkinter as tk
from tkinter import ttk, messagebox

from sensitivity import DesktopAlignment, GAMES, active_alignment


class DesktopSensitivityDialog(tk.Toplevel):
    def __init__(self, parent, mouse, on_apply):
        super().__init__(parent)
        self.title("端游灵敏度对齐 · 实测校准")
        self.transient(parent)
        self.resizable(False, False)
        self.mouse = dict(mouse)
        self.on_apply = on_apply
        self.alignment = active_alignment(mouse)
        self.base_x = mouse.get("sensitivity_x", mouse.get("sensitivity", .0003))
        self.base_y = mouse.get("sensitivity_y", mouse.get("sensitivity", .0003))
        if self.alignment:
            self.base_x, self.base_y = self.alignment.base_x, self.alignment.base_y
        body = ttk.Frame(self, padding=16)
        body.grid(sticky="nsew")
        ttk.Label(body, text=(
            "1. 固定鼠标 DPI，关闭两边的转向加速，选择相同的腰射 / 开镜状态。\n"
            "2. 在端游测量水平转一整圈的鼠标距离；再在当前项目中测一次。\n"
            "3. 填入下方测量值。首次请把目标灵敏度填成端游测量时的数值。"
        ), justify=tk.LEFT).grid(row=0, column=0, columnspan=3, sticky="w", pady=(0, 12))
        ttk.Label(body, text="端游配置").grid(row=1, column=0, sticky="w", pady=5)
        game = self.alignment.game if self.alignment else "delta_force"
        self.game_var = tk.StringVar(self, GAMES[game])
        self.game_combo = ttk.Combobox(body, textvariable=self.game_var,
                                       values=tuple(GAMES.values()), state="readonly", width=38)
        self.game_combo.grid(row=1, column=1, columnspan=2, sticky="w")
        self.game_combo.bind("<<ComboboxSelected>>", self.change_game)
        self.values = {}
        fields = (
            ("reference_sensitivity", "端游测量时的灵敏度", "游戏设置中的数值"),
            ("reference_cm360", "端游转一圈距离", "cm / 360°"),
            ("target_sensitivity", "想使用的端游灵敏度", "与测量值相同 = 实测对齐"),
            ("project_cm360", "项目基准转一圈距离", "cm / 360°，使用下方基准系数"),
        )
        for row, (key, label, unit) in enumerate(fields, 2):
            ttk.Label(body, text=label).grid(row=row, column=0, sticky="w", pady=6, padx=(0, 12))
            value = getattr(self.alignment, key) if self.alignment else ""
            variable = self.values[key] = tk.StringVar(self, str(value))
            ttk.Entry(body, textvariable=variable, width=18).grid(row=row, column=1, sticky="w")
            ttk.Label(body, text=unit).grid(row=row, column=2, sticky="w", padx=(8, 0))
            variable.trace_add("write", self.preview)
        self.baseline_var = tk.StringVar(self)
        self.update_baseline()
        ttk.Label(body, textvariable=self.baseline_var).grid(row=6, column=0, columnspan=3, sticky="w", pady=8)
        ttk.Button(body, text="以当前项目速度重新校准", command=self.recalibrate).grid(
            row=7, column=0, columnspan=3, sticky="w")
        self.preview_var = tk.StringVar(self)
        ttk.Label(body, textvariable=self.preview_var, foreground="#1565c0", justify=tk.LEFT).grid(
            row=8, column=0, columnspan=3, sticky="w", pady=12)
        ttk.Label(body, text=(
            "此配置使用实测距离，未内置游戏官方换算系数；目标数值变化按线性比例换算。\n"
            "水平对齐，垂直保持当前比例；FOV、镜头倍率和手游触屏灵敏度需另行校准。\n"
            "两次测量保持相同 DPI。更换游戏配置、触屏设置或画面方向后请重新测量。\n"
            "保存会暂停捕获；关闭此窗口后，点击「开始捕获」体验。"
        ), justify=tk.LEFT, foreground="#666666").grid(row=9, column=0, columnspan=3, sticky="w")
        buttons = ttk.Frame(body)
        buttons.grid(row=10, column=0, columnspan=3, sticky="e", pady=(14, 0))
        ttk.Button(buttons, text="取消", command=self.destroy).pack(side=tk.LEFT, padx=8)
        self.save_button = ttk.Button(buttons, text="保存并应用", command=self.commit)
        self.save_button.pack(side=tk.LEFT)
        self.preview()
        self.grab_set()

    def update_baseline(self):
        self.baseline_var.set(f"项目测量基准：水平 {self.base_x:.9g} / 垂直 {self.base_y:.9g}")

    def change_game(self, *_):
        # Mobile calibration is shared; desktop measurements belong to one game.
        for key in ("reference_sensitivity", "reference_cm360", "target_sensitivity"):
            self.values[key].set("")

    def recalibrate(self):
        self.base_x = self.mouse.get("sensitivity_x", self.mouse.get("sensitivity", .0003))
        self.base_y = self.mouse.get("sensitivity_y", self.mouse.get("sensitivity", .0003))
        self.values["project_cm360"].set("")
        self.update_baseline()
        self.preview()

    def candidate(self):
        game = next((key for key, label in GAMES.items() if label == self.game_var.get()), "")
        return DesktopAlignment(game=game, base_x=self.base_x, base_y=self.base_y,
                                **{key: value.get() for key, value in self.values.items()})

    def preview(self, *_):
        if not hasattr(self, "preview_var"):
            return
        try:
            alignment = self.candidate()
            sx, sy = alignment.gains
            text = (f"目标转一圈：{alignment.target_cm360:.4g} cm / 360°（测量时 DPI）\n"
                    f"应用系数：水平 {sx:.9g} / 垂直 {sy:.9g}")
            self.save_button.state(["!disabled"])
        except ValueError as exc:
            text = f"待完成校准：{exc}"
            self.save_button.state(["disabled"])
        self.preview_var.set(text)

    def commit(self):
        try:
            alignment = self.candidate()
        except ValueError as exc:
            messagebox.showerror("校准值无效", str(exc), parent=self)
            return
        if self.on_apply(alignment):
            self.destroy()
