"""Tk calibration form. No hooks, device I/O or game settings are changed here."""
from __future__ import annotations

import tkinter as tk
from tkinter import ttk, messagebox

from sensitivity import DesktopAlignment, GAMES, active_alignment
from ui_theme import C, style_window


class DesktopSensitivityDialog(tk.Toplevel):
    def __init__(self, parent, mouse, on_apply):
        super().__init__(parent)
        self.title("端游灵敏度对齐 · 实测校准")
        style_window(self)
        self.transient(parent)
        self.resizable(False, False)
        self.columnconfigure(0, weight=1)
        self.rowconfigure(0, weight=1)
        self.mouse = dict(mouse)
        self.on_apply = on_apply
        self.alignment = active_alignment(mouse)
        self.base_x = mouse.get("sensitivity_x", mouse.get("sensitivity", .0003))
        self.base_y = mouse.get("sensitivity_y", mouse.get("sensitivity", .0003))
        if self.alignment:
            self.base_x, self.base_y = self.alignment.base_x, self.alignment.base_y

        body = tk.Frame(self, bg=C["bg"], padx=24, pady=16)
        body.grid(sticky="nsew")
        body.columnconfigure(0, weight=1)

        def label(parent, text=None, *, color="text", size=10, bold=False, **kwargs):
            return tk.Label(parent, text=text, bg=parent.cget("bg"), fg=C[color],
                            font=("Microsoft YaHei UI", size, "bold" if bold else "normal"),
                            anchor="w", justify=tk.LEFT, **kwargs)

        label(body, "端游灵敏度校准", size=19, bold=True).grid(sticky="w")
        label(body, "用两次实测距离对齐水平转向，垂直方向保持当前比例。",
              color="muted").grid(sticky="w", pady=(3, 14))

        steps = tk.Frame(body, bg=C["accent_soft"], padx=14, pady=11)
        steps.grid(sticky="ew", pady=(0, 14))
        step_texts = (
            ("01  统一测量条件", "固定 DPI、关闭转向加速\n保持相同腰射 / 开镜状态"),
            ("02  测量转向距离", "分别在端游与当前项目中\n测量水平转一整圈的距离"),
            ("03  填写并预览", "首次目标灵敏度与测量值相同\n确认结果后保存并应用"),
        )
        for column, (title, detail) in enumerate(step_texts):
            steps.columnconfigure(column, weight=1, uniform="steps")
            step = tk.Frame(steps, bg=C["accent_soft"])
            step.grid(row=0, column=column, sticky="nw", padx=(0 if column == 0 else 12, 0))
            label(step, title, color="accent", size=10, bold=True).pack(anchor="w")
            label(step, detail, color="muted", size=9).pack(anchor="w", pady=(3, 0))

        form = tk.Frame(body, bg=C["surface"], highlightbackground=C["border"],
                        highlightthickness=1, padx=18, pady=14)
        form.grid(sticky="ew")
        form.columnconfigure(0, weight=1)
        form.columnconfigure(1, weight=1)
        label(form, "校准配置", size=11, bold=True).grid(row=0, column=0, sticky="w")
        game = self.alignment.game if self.alignment else "delta_force"
        self.game_var = tk.StringVar(self, GAMES[game])
        self.game_combo = ttk.Combobox(form, textvariable=self.game_var,
                                       values=tuple(GAMES.values()), state="readonly", width=29)
        self.game_combo.grid(row=0, column=1, sticky="e", ipady=3)
        self.game_combo.bind("<<ComboboxSelected>>", self.change_game)
        ttk.Separator(form).grid(row=1, column=0, columnspan=2, sticky="ew", pady=12)

        desktop = tk.Frame(form, bg=C["surface"])
        desktop.grid(row=2, column=0, sticky="nsew", padx=(0, 20))
        project = tk.Frame(form, bg=C["surface"])
        project.grid(row=2, column=1, sticky="nsew")
        for group in (desktop, project):
            group.columnconfigure(0, weight=1)
        label(desktop, "端游测量", color="accent", bold=True).grid(sticky="w", pady=(0, 8))
        label(project, "目标与项目", color="accent", bold=True).grid(sticky="w", pady=(0, 8))
        self.values = {}
        fields = (
            (desktop, "reference_sensitivity", "端游测量时的灵敏度", "游戏设置中的数值"),
            (desktop, "reference_cm360", "端游转一圈距离", "cm / 360°"),
            (project, "target_sensitivity", "想使用的端游灵敏度", "与测量值相同 = 实测对齐"),
            (project, "project_cm360", "项目基准转一圈距离", "cm / 360°，使用下方基准系数"),
        )
        for group, key, title, hint in fields:
            field = tk.Frame(group, bg=C["surface"])
            field.grid(sticky="ew", pady=(0, 6))
            field.columnconfigure(0, weight=1)
            label(field, title).grid(row=0, column=0, columnspan=2, sticky="w", pady=(0, 4))
            value = getattr(self.alignment, key) if self.alignment else ""
            variable = self.values[key] = tk.StringVar(self, str(value))
            ttk.Entry(field, textvariable=variable, width=12).grid(row=1, column=0, sticky="ew")
            label(field, hint, color="muted", size=9, wraplength=155).grid(
                row=1, column=1, sticky="w", padx=(8, 0))
            variable.trace_add("write", self.preview)

        baseline = tk.Frame(form, bg=C["bg"], padx=10, pady=8)
        baseline.grid(row=3, column=0, columnspan=2, sticky="ew", pady=(2, 0))
        baseline.columnconfigure(0, weight=1)
        self.baseline_var = tk.StringVar(self)
        self.update_baseline()
        label(baseline, textvariable=self.baseline_var, color="muted", size=9).grid(
            row=0, column=0, sticky="w", padx=(0, 10))
        ttk.Button(baseline, text="以当前项目速度重新校准", command=self.recalibrate).grid(
            row=0, column=1, sticky="e")

        result = tk.Frame(body, bg=C["accent_soft"], highlightbackground=C["border"],
                          highlightthickness=1, padx=16, pady=11)
        result.grid(sticky="ew", pady=(14, 0))
        label(result, "校准结果预览", color="accent", bold=True).pack(anchor="w")
        self.preview_var = tk.StringVar(self)
        label(result, textvariable=self.preview_var, color="accent", wraplength=660, height=2).pack(
            anchor="w", pady=(5, 0))

        label(body, (
            "实测换算：未内置游戏官方系数；目标数值变化按线性比例换算。\n"
            "FOV、镜头倍率与手游触屏灵敏度需另行校准；更换配置、触屏设置或画面方向后请重新测量。\n"
            "保存会暂停捕获。关闭此窗口后，点击「开始捕获」体验。"
        ), color="muted", size=9, wraplength=700).grid(sticky="w", pady=(11, 0))
        buttons = tk.Frame(body, bg=C["bg"])
        buttons.grid(sticky="e", pady=(16, 0))
        ttk.Button(buttons, text="取消", command=self.destroy, width=10).pack(side=tk.LEFT, padx=(0, 10))
        self.save_button = ttk.Button(buttons, text="保存并应用", command=self.commit,
                                      style="Primary.TButton", width=16)
        self.save_button.pack(side=tk.LEFT)
        self.preview()
        self.update_idletasks()
        self.geometry(f"{max(760, self.winfo_reqwidth())}x{self.winfo_reqheight()}")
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
