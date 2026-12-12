"""Screenshot editor with grouped joysticks, real key capture and undo/redo."""
from __future__ import annotations

import io
import math
import tkinter as tk
from pathlib import Path
from tkinter import messagebox, ttk
from typing import Any

from PIL import Image, ImageTk

from mapping import ProfileError, compile_profile, normalize_key, profile_to_dict
from profile_store import profile_revision, save_profile
from ui_theme import C, style_window

MARK_RADIUS = 11
COLORS = {"joystick": "#22c55e", "hold": "#ef4444", "tap": "#3b82f6"}
KINDS = ("tap", "hold", "joystick")
KIND_LABELS = {"tap": "单击（tap）", "hold": "按住（hold）", "joystick": "摇杆方向（joystick）"}
DIRECTION_VECTORS = {"up": (0, -1), "left": (-1, 0), "down": (0, 1), "right": (1, 0)}
DIRECTION_LABELS = {"up": "上（up）", "left": "左（left）", "down": "下（down）", "right": "右（right）"}
KEEP_DIRECTION = "保留当前端点"


def _set_joystick_direction(profile, binding, direction):
    if direction not in DIRECTION_VECTORS:
        raise ProfileError("请明确选择摇杆方向：上、左、下或右")
    keys = joystick_keys(profile)
    rx = max((abs(profile["bindings"][key]["to_x"] - binding["x"]) for key in keys), default=0) or .1
    ry = max((abs(profile["bindings"][key]["to_y"] - binding["y"]) for key in keys), default=0) or .1
    vx, vy = DIRECTION_VECTORS[direction]
    binding.update(to_x=binding["x"] + vx * rx, to_y=binding["y"] + vy * ry)


def with_joystick_direction(profile, key, direction=None, *, name=None):
    """Edit an explicit direction/rebind its key; None retains even oblique geometry."""
    candidate = profile_to_dict(compile_profile(profile))
    key = normalize_key(key)
    if key not in candidate["bindings"] or candidate["bindings"][key]["kind"] != "joystick":
        raise ProfileError("请选择已有的摇杆方向")
    name = normalize_key(name) if name is not None else key
    if name != key and name in candidate["bindings"]:
        raise ProfileError(f"{name} 已存在，请选择其他按键")
    binding = candidate["bindings"][key]
    if direction is not None:
        _set_joystick_direction(candidate, binding, direction)
    if name != key:
        candidate["bindings"][name] = candidate["bindings"].pop(key)
        sprint = candidate["joystick_options"].get("auto_sprint")
        if sprint and sprint["key"] == key:
            sprint["key"] = name
    return profile_to_dict(compile_profile(candidate))


def joystick_keys(profile):
    return sorted(key for key, binding in profile["bindings"].items() if binding.get("kind") == "joystick")


def move_binding(profile, key, x, y):
    """Move one button, or the whole legacy-compatible stick without distorting it."""
    if not math.isfinite(x) or not math.isfinite(y):
        raise ProfileError("坐标必须是有限数字")
    binding = profile["bindings"][key]
    if binding.get("kind") != "joystick":
        binding.update(x=max(0., min(1., x)), y=max(0., min(1., y)))
        return
    group = [profile["bindings"][name] for name in joystick_keys(profile)]
    dx, dy = x - binding["x"], y - binding["y"]
    all_x = [point for item in group for point in (item["x"], item["to_x"])]
    all_y = [point for item in group for point in (item["y"], item["to_y"])]
    dx, dy = max(-min(all_x), min(1. - max(all_x), dx)), max(-min(all_y), min(1. - max(all_y), dy))
    for item in group:
        item["x"] += dx
        item["y"] += dy
        item["to_x"] += dx
        item["to_y"] += dy


def resize_joystick(profile, rx, ry):
    keys = joystick_keys(profile)
    if not keys or not math.isfinite(rx) or not math.isfinite(ry) or rx <= 0 or ry <= 0:
        raise ProfileError("摇杆半径必须是正数")
    bindings = profile["bindings"]
    cx, cy = bindings[keys[0]]["x"], bindings[keys[0]]["y"]
    old_rx = max(abs(bindings[k]["to_x"] - cx) for k in keys) or rx
    old_ry = max(abs(bindings[k]["to_y"] - cy) for k in keys) or ry
    for key in keys:
        item = bindings[key]
        item["to_x"] = cx + (item["to_x"] - cx) * rx / old_rx
        item["to_y"] = cy + (item["to_y"] - cy) * ry / old_ry


def with_joystick_geometry(profile, x, y, rx, ry):
    """Set the whole stick's center/radii atomically, preserving directions."""
    values = (x, y, rx, ry)
    if any(not math.isfinite(value) for value in values):
        raise ProfileError("摇杆位置和半径必须是有限数字")
    if not 0 <= x <= 1 or not 0 <= y <= 1 or rx <= 0 or ry <= 0:
        raise ProfileError("摇杆中心必须在画面内，半径必须大于零")
    candidate = profile_to_dict(compile_profile(profile))
    keys = joystick_keys(candidate)
    if not keys:
        raise ProfileError("请先添加 WASD 摇杆方向")
    binding = candidate["bindings"][keys[0]]
    dx, dy = x - binding["x"], y - binding["y"]
    for key in keys:
        item = candidate["bindings"][key]
        item.update(x=x, y=y, to_x=item["to_x"] + dx, to_y=item["to_y"] + dy)
    resize_joystick(candidate, rx, ry)
    return profile_to_dict(compile_profile(candidate))


def with_mouse_geometry(profile, *, origin=None, bounds=None):
    """Validate geometry before replacing it; recenter only an implicit origin."""
    candidate = profile_to_dict(compile_profile(profile))
    mouse = candidate["mouse"]
    if bounds is not None:
        if len(bounds) != 4 or any(not math.isfinite(value) or not 0 <= value <= 1 for value in bounds):
            raise ProfileError("视角范围必须是画面内的四个有限坐标")
        left, top, right, bottom = bounds
        margin = mouse.get("edge_margin", 0)
        if left + margin >= right - margin or top + margin >= bottom - margin:
            raise ProfileError("视角范围过小，请留出边缘间距")
        mouse["bounds"] = list(bounds)
        ox, oy = mouse["origin"]
        if origin is None and not (left + margin < ox < right - margin and top + margin < oy < bottom - margin):
            mouse["origin"] = [(left + right) / 2, (top + bottom) / 2]
    if origin is not None:
        mouse["origin"] = list(origin)
    return profile_to_dict(compile_profile(candidate))


class EditHistory:
    def __init__(self, limit=100):
        self.undo_stack = []
        self.redo_stack = []
        self.limit = limit

    def record(self, before, after):
        if before != after:
            self.undo_stack.append(profile_to_dict(before))
            self.undo_stack = self.undo_stack[-self.limit:]
            self.redo_stack.clear()

    def undo(self, current):
        if not self.undo_stack:
            return current
        self.redo_stack.append(profile_to_dict(current))
        return self.undo_stack.pop()

    def redo(self, current):
        if not self.redo_stack:
            return current
        self.undo_stack.append(profile_to_dict(current))
        return self.redo_stack.pop()


def with_peace_joystick(profile):
    """Apply LD-style controls without replacing calibrated geometry or buttons.

    Timings are local tuning defaults, not an imported emulator configuration.
    """
    candidate = profile_to_dict(compile_profile(profile))
    bindings = candidate["bindings"]
    if any(bindings.get(key, {}).get("kind") != "joystick" for key in "WASD"):
        raise ProfileError("请先配置完整的 WASD 摇杆")
    options = candidate["joystick_options"]
    options.update(opposite="last", auto_sprint={
        "key": "W", "delay": .45, "extra_y": .06, "ramp": .12, "forward_full": True,
    })
    if "walk_modifier" not in options:
        for key in ("RSHIFT", "F6", "F7", "F8", "F9", "F10"):
            options["walk_modifier"] = {"key": key, "scale": .4}
            try:
                return profile_to_dict(compile_profile(candidate))
            except ProfileError:
                continue
        raise ProfileError("请先为慢走腾出 RSHIFT 或 F6～F10 中的一个按键")
    return profile_to_dict(compile_profile(candidate))


def with_new_binding(profile, name, kind, direction=None):
    """Build a validated copy; joystick direction is explicit, never inferred from a key."""
    name = normalize_key(name)
    candidate = profile_to_dict(profile)
    if candidate.get("joystick") is not None:
        candidate = profile_to_dict(compile_profile(candidate))
    if name in candidate["bindings"]:
        raise ProfileError(f"{name} 已存在，请直接编辑已有按键")
    binding = {"kind": kind, "x": .5, "y": .5}
    if kind == "joystick":
        keys = joystick_keys(candidate)
        if keys:
            center = candidate["bindings"][keys[0]]
            binding.update(x=center["x"], y=center["y"])
        _set_joystick_direction(candidate, binding, direction)
    candidate["bindings"][name] = binding
    compile_profile(candidate)
    return candidate


class AddKeyDialog(tk.Toplevel):
    def __init__(self, master, existing: set[str], validate=None):
        super().__init__(master)
        self.title("添加键位")
        style_window(self)
        self.result = None
        self.existing = existing
        self.validate = validate
        self.resizable(False, False)
        self.transient(master)
        self.grab_set()
        body = ttk.Frame(self, padding=24)
        body.pack(fill=tk.BOTH, expand=True, padx=1, pady=1)
        ttk.Label(body, text="添加一个新键位", style="Heading.TLabel").pack(anchor=tk.W)
        ttk.Label(body, text="先选择动作类型，再按下键盘按键或滚动鼠标滚轮。",
                  style="Muted.TLabel").pack(anchor=tk.W, pady=(6, 18))
        self.name_var = tk.StringVar(value="等待按键…")
        tk.Label(body, textvariable=self.name_var, anchor=tk.CENTER,
                 font=("Segoe UI", 20, "bold"), fg=C["accent"], bg=C["accent_soft"],
                 padx=16, pady=18).pack(fill=tk.X, pady=(0, 18))
        fields = ttk.Frame(body)
        fields.pack(fill=tk.X)
        fields.columnconfigure(1, weight=1)
        ttk.Label(fields, text="动作类型").grid(row=0, column=0, sticky=tk.W, padx=(0, 18), pady=6)
        self.kind_var = tk.StringVar(value=KIND_LABELS["tap"])
        self.kind_selector = ttk.Combobox(fields, textvariable=self.kind_var, state="readonly",
                                         values=list(KIND_LABELS.values()), width=28)
        self.kind_selector.grid(row=0, column=1, sticky=tk.EW, pady=6)
        self.kind_selector.bind("<<ComboboxSelected>>", lambda _e: self.focus_set())
        ttk.Label(fields, text="摇杆方向").grid(row=1, column=0, sticky=tk.W, padx=(0, 18), pady=6)
        self.direction_var = tk.StringVar()
        self.direction_selector = ttk.Combobox(fields, textvariable=self.direction_var, state="readonly",
                                              values=list(DIRECTION_LABELS.values()), width=28)
        self.direction_selector.grid(row=1, column=1, sticky=tk.EW, pady=6)
        self.direction_selector.bind("<<ComboboxSelected>>", lambda _e: self.focus_set())
        ttk.Label(body, text="仅摇杆动作需要先选择上、左、下、右方向。",
                  style="Caption.TLabel").pack(anchor=tk.W, pady=(2, 16))
        self.direction = None
        ttk.Separator(body).pack(fill=tk.X, pady=(0, 16))
        ttk.Label(body, text="也可以直接选择鼠标或特殊按键", style="Muted.TLabel").pack(anchor=tk.W)
        mouse_bar = ttk.Frame(body)
        mouse_bar.pack(fill=tk.X, pady=(8, 0))
        for index, (name, label) in enumerate((("MOUSE_LEFT", "鼠标左"), ("MOUSE_RIGHT", "鼠标右"), ("MOUSE_MIDDLE", "鼠标中"), ("MOUSE_4", "侧键4"), ("MOUSE_5", "侧键5"))):
            mouse_bar.columnconfigure(index, weight=1)
            ttk.Button(mouse_bar, text=label, width=7, command=lambda value=name: self._choose(value)).grid(
                row=0, column=index, sticky=tk.EW, padx=(0 if index == 0 else 4, 0))
        extra_bar = ttk.Frame(body)
        extra_bar.pack(fill=tk.X, pady=(8, 0))
        for index, (name, label) in enumerate((("MOUSE_WHEEL_UP", "滚轮向上 ↑"), ("MOUSE_WHEEL_DOWN", "滚轮向下 ↓"), ("CAPSLOCK", "Caps Lock"), ("TAB", "Tab"))):
            extra_bar.columnconfigure(index, weight=1)
            ttk.Button(extra_bar, text=label, command=lambda value=name: self._choose(value)).grid(
                row=0, column=index, sticky=tk.EW, padx=(0 if index == 0 else 4, 0))
        self.error_var = tk.StringVar()
        ttk.Label(body, textvariable=self.error_var, foreground=C["danger"], wraplength=460).pack(
            fill=tk.X, pady=(12, 8))
        footer = ttk.Frame(body)
        footer.pack(fill=tk.X)
        ttk.Label(footer, text="按下即创建 · Esc 取消", style="Caption.TLabel").pack(side=tk.LEFT)
        ttk.Button(footer, text="取消", style="Quiet.TButton", command=self.destroy).pack(side=tk.RIGHT)
        self.bind("<KeyPress>", self._capture)
        self.bind("<MouseWheel>", self._capture_wheel)
        self.kind_selector.bind("<MouseWheel>", self._capture_wheel)
        self.bind("<Escape>", self._cancel)
        self.wait_visibility()
        self.focus_set()
        self.wait_window(self)

    def _cancel(self, _event):
        self.destroy()
        return "break"

    def _capture(self, event):
        # Let the type selector keep its normal keyboard navigation.
        if event.widget in (self.kind_selector, self.direction_selector):
            return
        self._choose(event.keysym)
        return "break"

    def _capture_wheel(self, event):
        if event.delta:
            self._choose("MOUSE_WHEEL_UP" if event.delta > 0 else "MOUSE_WHEEL_DOWN")
        return "break"

    def _choose(self, key):
        self.name_var.set(key)
        self._ok()

    def _ok(self):
        try:
            name = normalize_key(self.name_var.get())
            self.name_var.set(name)
            if name in self.existing:
                raise ProfileError(f"{name} 已存在，请直接拖动已有按键")
            kind = next(key for key, value in KIND_LABELS.items() if value == self.kind_var.get())
            self.direction = next((key for key, value in DIRECTION_LABELS.items()
                                   if value == self.direction_var.get()), None)
            if kind == "joystick" and self.direction is None:
                raise ProfileError("请先明确选择摇杆方向，再按要绑定的键")
            if self.validate:
                if kind == "joystick":
                    self.validate(name, kind, self.direction)
                else:
                    self.validate(name, kind)
        except ProfileError as exc:
            self.error_var.set(str(exc))
            self.focus_set()
            return
        self.result = name, kind
        self.destroy()


class KeyEditor(tk.Toplevel):
    def __init__(self, master, profile: dict[str, Any], profile_path: Path, png_bytes: bytes,
                 on_save=None, persist=None):
        super().__init__(master)
        self.title(f"按键位置编辑器 - {profile_path.name}")
        style_window(self)
        self.profile = profile_to_dict(compile_profile(profile))
        self.profile_path = profile_path
        self.on_save = on_save
        self.persist = persist
        self._revision = profile_revision(profile_path)
        self.history = EditHistory()
        self.image = Image.open(io.BytesIO(png_bytes)).convert("RGB")
        self.img_w, self.img_h = self.image.size
        # Leave room for the tools and window chrome; image-local coordinates stay unchanged.
        available_w = max(640, self.winfo_screenwidth() - 340)
        available_h = max(360, self.winfo_screenheight() - 360)
        self.scale = min(1280 / self.img_w, 720 / self.img_h,
                         available_w / self.img_w, available_h / self.img_h, 1.)
        disp_w, disp_h = max(1, int(self.img_w * self.scale)), max(1, int(self.img_h * self.scale))
        self.photo = ImageTk.PhotoImage(self.image.resize((disp_w, disp_h)))
        self.columnconfigure(0, weight=1)
        self.rowconfigure(1, weight=1)
        self.minsize(920, 680)

        header = ttk.Frame(self, padding=(24, 18))
        header.grid(row=0, column=0, sticky=tk.EW)
        header.columnconfigure(0, weight=1)
        ttk.Label(header, text="按键位置编辑器", style="Title.TLabel").grid(row=0, column=0, sticky=tk.W)
        ttk.Label(header, text="拖动键位定位，双击编辑属性；右键删除。所有修改在保存后生效。",
                  style="Muted.TLabel").grid(row=1, column=0, sticky=tk.W, pady=(6, 0))
        tk.Label(header, text=f"{self.img_w} × {self.img_h}\n{profile_path.name}",
                 bg=C["accent_soft"], fg=C["accent"], padx=14, pady=8,
                 font=("Segoe UI", 10), justify=tk.RIGHT).grid(row=0, column=1, rowspan=2, padx=(20, 0))

        workspace = tk.Frame(self, bg=C["bg"])
        workspace.grid(row=1, column=0, sticky=tk.NSEW, padx=20, pady=16)
        workspace.rowconfigure(0, weight=1)
        workspace.columnconfigure(1, weight=1)
        sidebar_border = tk.Frame(workspace, bg=C["border"], padx=1, pady=1)
        sidebar_border.grid(row=0, column=0, sticky=tk.NS, padx=(0, 16))
        sidebar = ttk.Frame(sidebar_border, padding=(14, 14))
        sidebar.pack(fill=tk.BOTH, expand=True)
        for group, actions in (
            ("摇杆控制", (
                ("移动 WASD 摇杆", lambda: self.begin_placement("joystick")),
                ("摇杆位置 / 大小", self.joystick_properties),
                ("摇杆方向 / 绑定", self.joystick_direction_properties),
                ("摇杆手感", self.joystick_behavior),
                ("奔跑摇杆（本地预设）", self.apply_peace_joystick),
            )),
            ("视角控制", (
                ("设置视角起点", lambda: self.begin_placement("origin")),
                ("框选视角范围", lambda: self.begin_placement("bounds")),
                ("视角位置 / 范围", self.mouse_position_properties),
                ("视角参数", self.mouse_properties),
            )),
        ):
            if group == "视角控制":
                ttk.Separator(sidebar).pack(fill=tk.X, pady=(14, 14))
            ttk.Label(sidebar, text=group, style="Heading.TLabel").pack(anchor=tk.W, pady=(0, 8))
            for label, command in actions:
                ttk.Button(sidebar, text=label, width=21, padding=(10, 3), command=command).pack(fill=tk.X, pady=1)

        preview = tk.Frame(workspace, bg=C["border"], padx=1, pady=1)
        preview.grid(row=0, column=1, sticky=tk.NSEW)
        preview.rowconfigure(1, weight=1)
        preview.columnconfigure(0, weight=1)
        legend = ttk.Frame(preview, padding=(12, 9))
        legend.grid(row=0, column=0, sticky=tk.EW)
        ttk.Label(legend, text="画面预览", style="Heading.TLabel").pack(side=tk.LEFT)
        for text, color in (("● 摇杆", COLORS["joystick"]), ("● 单击", COLORS["tap"]),
                            ("● 按住", COLORS["hold"])):
            ttk.Label(legend, text=text, foreground=color).pack(side=tk.RIGHT, padx=(10, 0))
        viewport = tk.Frame(preview, bg="#182338")
        viewport.grid(row=1, column=0, sticky=tk.NSEW)
        viewport.rowconfigure(0, weight=1)
        viewport.columnconfigure(0, weight=1)
        self.canvas = tk.Canvas(viewport, width=disp_w, height=disp_h, bg="#182338",
                                highlightthickness=0, bd=0)
        self.canvas.grid(row=0, column=0)
        self.canvas.create_image(0, 0, image=self.photo, anchor=tk.NW)
        self.marks = {}
        self.labels = {}
        self.drag_key = None
        self.selected_key = None
        self.drag_before = None
        self.edit_mode = None
        self.region_start = None
        self.drag_target = None
        self._redraw()
        self.canvas.bind("<Button-1>", self._on_press)
        self.canvas.bind("<B1-Motion>", self._on_drag)
        self.canvas.bind("<ButtonRelease-1>", self._on_release)
        self.canvas.bind("<Button-3>", self._on_right_click)
        self.bind("<Control-z>", lambda _e: self.undo())
        self.bind("<Control-y>", lambda _e: self.redo())
        self.bind("<Escape>", lambda _e: self.cancel_placement())
        self.canvas.bind("<Double-Button-1>", self._on_double_click)
        footer = ttk.Frame(self, padding=(20, 12))
        footer.grid(row=2, column=0, sticky=tk.EW)
        footer.columnconfigure(0, weight=1)
        self.status_var = tk.StringVar(value="拖动绿色摇杆调整位置 · 黄色框控制视角范围 · 蓝色十字为视角起点")
        self.status_label = ttk.Label(footer, textvariable=self.status_var, style="Muted.TLabel",
                                      wraplength=840, anchor=tk.W)
        self.status_label.grid(row=0, column=0, columnspan=2, sticky=tk.EW, pady=(0, 12))
        footer.bind("<Configure>", lambda event: self.status_label.configure(wraplength=max(300, event.width - 40)))
        actions = ttk.Frame(footer)
        actions.grid(row=1, column=0, sticky=tk.W)
        for label, command in (("＋ 添加键位", self.add_key), ("撤销", self.undo),
                               ("重做", self.redo), ("键位属性", self.properties)):
            ttk.Button(actions, text=label, command=command).pack(side=tk.LEFT, padx=(0, 8))
        commit_bar = ttk.Frame(footer)
        commit_bar.grid(row=1, column=1, sticky=tk.E)
        ttk.Button(commit_bar, text="取消", style="Quiet.TButton", command=self.destroy).pack(side=tk.LEFT, padx=(0, 8))
        ttk.Button(commit_bar, text="保存修改", style="Primary.TButton", command=self.save).pack(side=tk.LEFT)

    def _to_canvas(self, nx, ny):
        return nx * self.img_w * self.scale, ny * self.img_h * self.scale

    def _to_norm(self, cx, cy):
        return max(0., min(1., cx / (self.img_w * self.scale))), max(0., min(1., cy / (self.img_h * self.scale)))

    def _visible_keys(self):
        group = joystick_keys(self.profile)
        return [key for key in self.profile["bindings"] if key not in group or key == group[0]]

    def _redraw(self):
        self.canvas.delete("binding")
        self.canvas.delete("look_bounds")
        self.marks.clear()
        self.labels.clear()
        mouse = self.profile["mouse"]
        left, top = self._to_canvas(*mouse["bounds"][:2])
        right, bottom = self._to_canvas(*mouse["bounds"][2:])
        self.canvas.create_rectangle(left, top, right, bottom, outline="#facc15", width=2, dash=(5, 4), tags="look_bounds")
        self.canvas.create_text((left + right) / 2, top + 12, text="视角范围 · 拖边移动 / 拖角缩放", fill="#facc15", tags="look_bounds")
        for x, y in ((left, top), (right, top), (left, bottom), (right, bottom)):
            self.canvas.create_rectangle(x-5, y-5, x+5, y+5, fill="#facc15", outline="#713f12", tags="look_bounds")
        ox, oy = self._to_canvas(*mouse["origin"])
        self.canvas.create_oval(ox-9, oy-9, ox+9, oy+9, outline="#38bdf8", width=2, tags="look_bounds")
        self.canvas.create_line(ox-15, oy, ox+15, oy, fill="#38bdf8", width=2, tags="look_bounds")
        self.canvas.create_line(ox, oy-15, ox, oy+15, fill="#38bdf8", width=2, tags="look_bounds")
        self.canvas.create_text(ox, oy+25, text="视角起点", fill="#38bdf8", tags="look_bounds")
        for key in self._visible_keys():
            self._draw_mark(key, self.profile["bindings"][key])

    def _draw_mark(self, key, binding):
        cx, cy = self._to_canvas(binding["x"], binding["y"])
        kind = binding.get("kind", "tap")
        color = COLORS[kind]
        label = key
        if kind == "joystick":
            keys = joystick_keys(self.profile)
            label = "/".join(keys)
            rx = max(abs(self.profile["bindings"][name]["to_x"] - binding["x"]) for name in keys)
            ry = max(abs(self.profile["bindings"][name]["to_y"] - binding["y"]) for name in keys)
            px, py = self._to_canvas(rx, ry)
            self.canvas.create_oval(cx - px, cy - py, cx + px, cy + py, outline=color, dash=(4, 3), tags="binding")
        r = MARK_RADIUS
        if key == self.selected_key:
            self.canvas.create_oval(cx-r-5, cy-r-5, cx+r+5, cy+r+5, outline="#facc15", width=2, tags="binding")
        self.marks[key] = self.canvas.create_oval(cx-r, cy-r, cx+r, cy+r, outline=color, width=3, tags="binding")
        self.labels[key] = self.canvas.create_text(cx, cy-r-9, text=label, fill=color, font=("Segoe UI", 10, "bold"), tags="binding")

    def _hit(self, cx, cy):
        best_key, best_dist = None, 22.
        for key in reversed(self._visible_keys()):
            binding = self.profile["bindings"][key]
            mx, my = self._to_canvas(binding["x"], binding["y"])
            dist = min(math.hypot(cx-mx, cy-my), math.hypot(cx-mx, cy-(my-MARK_RADIUS-9)))
            if dist < best_dist:
                best_key, best_dist = key, dist
        return best_key, "mark" if best_key else None

    def begin_placement(self, mode):
        if mode == "joystick" and not joystick_keys(self.profile):
            self.status_var.set("请先用 ＋按键 添加 WASD 摇杆方向")
            return
        self.cancel_placement()
        self.edit_mode = mode
        self.canvas.configure(cursor="crosshair")
        self.status_var.set({"joystick": "点击画面设置 WASD 摇杆中心；Esc 取消", "origin": "点击黄色范围内设置视角起点；Esc 取消", "bounds": "在画面拖出新的视角范围；Esc 取消"}[mode])

    def cancel_placement(self):
        if self.drag_before is not None:
            self.profile = self.drag_before
        self.edit_mode = self.region_start = self.drag_target = None
        self.drag_key = self.drag_before = None
        self.canvas.delete("selection")
        self.canvas.configure(cursor="")
        self._redraw()
        if hasattr(self, "status_var"):
            self.status_var.set("定位已结束 · 可继续拖动或保存")

    def _commit_geometry(self, candidate, message):
        before = profile_to_dict(self.profile)
        self.profile = candidate
        self.history.record(before, self.profile)
        self._redraw()
        self.status_var.set(message + " · 点击保存后生效")

    def _hit_look(self, x, y):
        mouse = self.profile["mouse"]
        ox, oy = self._to_canvas(*mouse["origin"])
        if math.hypot(x-ox, y-oy) <= 18:
            return "origin"
        left, top = self._to_canvas(*mouse["bounds"][:2])
        right, bottom = self._to_canvas(*mouse["bounds"][2:])
        for label, cx, cy in (("nw", left, top), ("ne", right, top), ("sw", left, bottom), ("se", right, bottom)):
            if abs(x-cx) <= 10 and abs(y-cy) <= 10:
                return label
        if ((left <= x <= right and min(abs(y-top), abs(y-bottom)) <= 7)
                or (top <= y <= bottom and min(abs(x-left), abs(x-right)) <= 7)):
            return "bounds"
        return None

    def _on_double_click(self, event):
        if not self.edit_mode:
            if self.selected_key:
                self.properties()
            elif self._hit_look(event.x, event.y):
                self.mouse_position_properties()

    def _on_press(self, event):
        point = self._to_norm(event.x, event.y)
        if self.edit_mode in ("joystick", "origin"):
            try:
                if self.edit_mode == "joystick":
                    candidate = profile_to_dict(self.profile)
                    key = joystick_keys(candidate)[0]
                    move_binding(candidate, key, *point)
                    candidate = profile_to_dict(compile_profile(candidate))
                    self.selected_key = key
                    message = "WASD 摇杆位置已更新（边缘自动保留摇杆半径）"
                else:
                    candidate = with_mouse_geometry(self.profile, origin=point)
                    message = "视角起点已更新"
                self.cancel_placement()
                self._commit_geometry(candidate, message)
            except (ProfileError, ValueError) as exc:
                self.status_var.set(str(exc) + " · 请重新点击；Esc 取消")
            return
        if self.edit_mode == "bounds":
            self.region_start = point
            return
        self.drag_key, _ = self._hit(event.x, event.y)
        self.selected_key = self.drag_key
        self.drag_target = None if self.drag_key else self._hit_look(event.x, event.y)
        self.drag_before = profile_to_dict(self.profile) if self.drag_key or self.drag_target else None
        self.region_start = point if self.drag_target else None
        self._redraw()

    def _on_drag(self, event):
        point = self._to_norm(event.x, event.y)
        if self.edit_mode == "bounds" and self.region_start is not None:
            self.canvas.delete("selection")
            self.canvas.create_rectangle(*self._to_canvas(*self.region_start), *self._to_canvas(*point), outline="#38bdf8", width=2, dash=(3, 3), tags="selection")
            return
        if self.drag_key:
            move_binding(self.profile, self.drag_key, *point)
            self._redraw()
        elif self.drag_target and self.drag_before is not None:
            try:
                if self.drag_target == "origin":
                    candidate = with_mouse_geometry(self.drag_before, origin=point)
                else:
                    mouse = self.drag_before["mouse"]
                    left, top, right, bottom = mouse["bounds"]
                    if self.drag_target == "bounds":
                        dx = max(-left, min(1-right, point[0]-self.region_start[0]))
                        dy = max(-top, min(1-bottom, point[1]-self.region_start[1]))
                        candidate = with_mouse_geometry(self.drag_before,
                            bounds=[left+dx, top+dy, right+dx, bottom+dy],
                            origin=[mouse["origin"][0]+dx, mouse["origin"][1]+dy])
                    else:
                        if "w" in self.drag_target:
                            left = point[0]
                        if "e" in self.drag_target:
                            right = point[0]
                        if "n" in self.drag_target:
                            top = point[1]
                        if "s" in self.drag_target:
                            bottom = point[1]
                        candidate = with_mouse_geometry(self.drag_before, bounds=[left, top, right, bottom])
                self.profile = candidate
                self._redraw()
            except (ProfileError, ValueError) as exc:
                self.status_var.set(str(exc))

    def _on_release(self, event):
        if self.edit_mode == "bounds" and self.region_start is not None:
            x, y = self._to_norm(event.x, event.y)
            sx, sy = self.region_start
            self.region_start = None
            self.canvas.delete("selection")
            try:
                candidate = with_mouse_geometry(self.profile, bounds=[min(x, sx), min(y, sy), max(x, sx), max(y, sy)])
            except (ProfileError, ValueError) as exc:
                self.status_var.set(str(exc) + " · 请重新框选；Esc 取消")
                return
            self.cancel_placement()
            self._commit_geometry(candidate, "视角范围已更新；起点在范围外时自动居中")
            return
        if self.drag_before is not None:
            self.history.record(self.drag_before, self.profile)
            self.status_var.set("位置已更新 · 可撤销 / 重做 · 点击保存后生效")
        self.drag_key = self.drag_before = self.drag_target = self.region_start = None

    def undo(self):
        self.cancel_placement()
        self.profile = self.history.undo(self.profile)
        self._redraw()

    def redo(self):
        self.cancel_placement()
        self.profile = self.history.redo(self.profile)
        self._redraw()

    def _on_right_click(self, event):
        key, _ = self._hit(event.x, event.y)
        if key and messagebox.askyesno("删除", f"删除 {key}（摇杆将整组删除）？", parent=self):
            before = profile_to_dict(self.profile)
            keys = joystick_keys(self.profile) if self.profile["bindings"][key]["kind"] == "joystick" else [key]
            for name in keys:
                self.profile["bindings"].pop(name)
            sprint = self.profile.get("joystick_options", {}).get("auto_sprint")
            if sprint and sprint["key"] in keys:
                self.profile["joystick_options"].pop("auto_sprint")
            if not joystick_keys(self.profile):
                self.profile.get("joystick_options", {}).pop("radius_modifier", None)
                self.profile.get("joystick_options", {}).pop("walk_modifier", None)
            self.history.record(before, self.profile)
            self._redraw()

    def add_key(self):
        dialog = AddKeyDialog(self, set(self.profile["bindings"]),
                              validate=lambda name, kind, direction=None: with_new_binding(self.profile, name, kind, direction))
        if not dialog.result:
            return
        name, kind = dialog.result
        before = profile_to_dict(self.profile)
        self.profile = with_new_binding(self.profile, name, kind, dialog.direction)
        self.selected_key = joystick_keys(self.profile)[0] if kind == "joystick" else name
        self.history.record(before, self.profile)
        self._redraw()
        self.status_var.set(f"{name} 已创建 · 拖动高亮按键到目标位置，再点保存")
        self.canvas.focus_set()

    def _form(self, title, values, apply, choices=None):
        dialog = tk.Toplevel(self)
        dialog.title(title)
        style_window(dialog)
        dialog.configure(bg=C["surface"])
        dialog.transient(self)
        dialog.resizable(False, False)
        dialog.grab_set()
        variables = {}
        rows = min(13, max(6, (self.winfo_screenheight() - 300) // 50), len(values))
        columns = ((len(values) - 1) // rows + 1) * 2
        ttk.Label(dialog, text=title, style="Heading.TLabel", wraplength=740).grid(
            row=0, column=0, columnspan=columns, padx=24, pady=(22, 6), sticky=tk.W)
        ttk.Label(dialog, text="调整参数后点击应用；回到编辑器保存后生效。", style="Muted.TLabel").grid(
            row=1, column=0, columnspan=columns, padx=24, pady=(0, 18), sticky=tk.W)
        for index, (name, value) in enumerate(values.items()):
            row, column = index % rows + 2, (index // rows) * 2
            label = {"jitter": "微动幅度（归一化，0 关闭）",
                     "jitter_hz": "微动变化速度（1～60，越高越快）",
                     "tap_ms": "点按持续毫秒（0 即时；仅 tap 生效）",
                     "radius_modifier": "按住变更摇杆半径（true/false）",
                     "radius_key": "半径修饰键（如 LSHIFT）",
                     "radius_scale": "按住时半径倍率（如 1.8）",
                     "auto_sprint": "长按自动奔跑（true/false）",
                     "sprint_key": "前进键",
                     "sprint_delay": "长按多久上推（秒）",
                     "sprint_extra_y": "额外上推（画面高度比例）",
                     "sprint_ramp": "上推过渡时间（秒）",
                     "sprint_forward_full": "斜向奔跑保持前推量（true/false）",
                     "walk_modifier": "启用按住慢走（true/false）",
                     "walk_key": "慢走键（如 RSHIFT）",
                     "walk_scale": "慢走半径倍率（0.1～1）",
                     "opposite": "反向键：last 后按优先 / cancel 抵消"}.get(name, name)
            ttk.Label(dialog, text=label).grid(row=row, column=column, padx=(24, 12), pady=7, sticky=tk.W)
            variable = tk.StringVar(value=str(value))
            variables[name] = variable
            if choices and name in choices:
                ttk.Combobox(dialog, textvariable=variable, values=choices[name], state="readonly",
                             width=28).grid(row=row, column=column+1, padx=(0, 24), pady=7, sticky=tk.EW)
            else:
                ttk.Entry(dialog, textvariable=variable, width=30).grid(
                    row=row, column=column+1, padx=(0, 24), pady=7, sticky=tk.EW)
        def commit():
            before = profile_to_dict(self.profile)
            try:
                apply({name: variable.get().strip() for name, variable in variables.items()})
                compile_profile(self.profile)
            except (ProfileError, ValueError, TypeError) as exc:
                self.profile = before
                messagebox.showerror("属性无效", str(exc), parent=dialog)
                return
            self.history.record(before, self.profile)
            self._redraw()
            dialog.destroy()
        ttk.Separator(dialog).grid(row=rows+2, column=0, columnspan=columns, sticky=tk.EW, pady=(16, 0))
        ttk.Button(dialog, text="取消", style="Quiet.TButton", command=dialog.destroy).grid(
            row=rows+3, column=columns-2, sticky=tk.E, padx=12, pady=18)
        ttk.Button(dialog, text="应用", style="Primary.TButton", command=commit).grid(
            row=rows+3, column=columns-1, sticky=tk.E, padx=(0, 24), pady=18)
        dialog.bind("<Escape>", lambda _event: dialog.destroy())

    def joystick_properties(self):
        self.cancel_placement()
        keys = joystick_keys(self.profile)
        if not keys:
            self.status_var.set("请先用 ＋按键 添加 WASD 摇杆方向")
            return
        binding = self.profile["bindings"][keys[0]]
        rx = max(abs(self.profile["bindings"][key]["to_x"]-binding["x"]) for key in keys) or .1
        ry = max(abs(self.profile["bindings"][key]["to_y"]-binding["y"]) for key in keys) or .1
        values = {"中心 X（像素）": round(binding["x"]*self.img_w, 4),
                  "中心 Y（像素）": round(binding["y"]*self.img_h, 4),
                  "水平半径（像素）": round(rx*self.img_w, 4),
                  "垂直半径（像素）": round(ry*self.img_h, 4)}
        def apply(data):
            x, y, rx, ry = (float(data[name]) for name in values)
            self.profile = with_joystick_geometry(self.profile, x/self.img_w, y/self.img_h, rx/self.img_w, ry/self.img_h)
            self.status_var.set("摇杆位置和大小已更新 · 点击保存后生效")
        self._form(f"摇杆位置 / 大小（画面 {self.img_w}×{self.img_h}，左上角为原点）", values, apply)

    def joystick_direction_properties(self):
        self.cancel_placement()
        keys = joystick_keys(self.profile)
        if not keys:
            self.status_var.set("请先用 ＋按键 选择摇杆类型和方向，再按要绑定的键")
            return
        key = self.selected_key if self.selected_key in keys else keys[0]
        values = {"已有方向按键": key, "重绑为（留空保留按键）": "", "方向": KEEP_DIRECTION}
        def apply(data):
            choice = data["方向"]
            if choice == KEEP_DIRECTION:
                direction = None
            else:
                direction = next((name for name, label in DIRECTION_LABELS.items() if label == choice), None)
                if direction is None:
                    raise ProfileError("请选择上、左、下、右或保留当前端点")
            old_key = normalize_key(data["已有方向按键"])
            name = data["重绑为（留空保留按键）"] or old_key
            self.profile = with_joystick_direction(self.profile, old_key, direction, name=name)
            self.selected_key = joystick_keys(self.profile)[0]
            self.status_var.set("摇杆方向 / 绑定已更新 · 点击保存后生效")
        self._form("摇杆方向 / 绑定（选择已有按键后编辑；方向与键名无关）", values, apply,
                   choices={"已有方向按键": keys, "方向": [KEEP_DIRECTION, *DIRECTION_LABELS.values()]})

    def apply_peace_joystick(self):
        self.cancel_placement()
        before = profile_to_dict(self.profile)
        try:
            candidate = with_peace_joystick(self.profile)
        except ProfileError as exc:
            messagebox.showerror("摇杆方案", str(exc), parent=self)
            return
        self.profile = candidate
        self.history.record(before, candidate)
        self._redraw()
        key = candidate["joystick_options"]["walk_modifier"]["key"]
        self.status_var.set(f"奔跑摇杆（本地预设）：W 长按 0.45 秒奔跑 · {key} 按住慢走 · 反向后按优先 · 点击保存生效")

    def joystick_behavior(self):
        keys = joystick_keys(self.profile)
        if not keys:
            self.status_var.set("请先添加 WASD 摇杆方向")
            return
        self.selected_key = keys[0]
        self.properties()

    def mouse_position_properties(self):
        self.cancel_placement()
        mouse = self.profile["mouse"]
        values = {"起点 X（像素）": round(mouse["origin"][0]*self.img_w, 4),
                  "起点 Y（像素）": round(mouse["origin"][1]*self.img_h, 4),
                  "左边界（像素）": round(mouse["bounds"][0]*self.img_w, 4),
                  "上边界（像素）": round(mouse["bounds"][1]*self.img_h, 4),
                  "右边界（像素）": round(mouse["bounds"][2]*self.img_w, 4),
                  "下边界（像素）": round(mouse["bounds"][3]*self.img_h, 4)}
        def apply(data):
            ox, oy, left, top, right, bottom = (float(data[name]) for name in values)
            self.profile = with_mouse_geometry(self.profile,
                origin=[ox/self.img_w, oy/self.img_h],
                bounds=[left/self.img_w, top/self.img_h, right/self.img_w, bottom/self.img_h])
            self.status_var.set("视角位置和范围已更新 · 点击保存后生效")
        self._form(f"视角位置 / 范围（画面 {self.img_w}×{self.img_h}，起点须在范围内）", values, apply)

    def properties(self):
        key = self.selected_key
        if key not in self.profile["bindings"]:
            return
        binding = self.profile["bindings"][key]
        values = {"x": binding["x"], "y": binding["y"]}
        if binding["kind"] == "joystick":
            keys = joystick_keys(self.profile)
            values.update(radius_x=max(abs(self.profile["bindings"][name]["to_x"]-binding["x"]) for name in keys) or .1, radius_y=max(abs(self.profile["bindings"][name]["to_y"]-binding["y"]) for name in keys) or .1, opposite=self.profile["joystick_options"]["opposite"])
            modifier = self.profile["joystick_options"].get("radius_modifier", {})
            values.update(radius_modifier=str(bool(modifier)).lower(), radius_key=modifier.get("key", "LSHIFT"), radius_scale=modifier.get("scale", 1.8))
            sprint = self.profile["joystick_options"].get("auto_sprint", {})
            values.update(auto_sprint=str(bool(sprint)).lower(), sprint_key=sprint.get("key", "W"), sprint_delay=sprint.get("delay", 2.), sprint_extra_y=sprint.get("extra_y", .06), sprint_ramp=sprint.get("ramp", .15), sprint_forward_full=str(sprint.get("forward_full", False)).lower())
            walk = self.profile["joystick_options"].get("walk_modifier", {})
            values.update(walk_modifier=str(bool(walk)).lower(), walk_key=walk.get("key", "RSHIFT"), walk_scale=walk.get("scale", .4))
        else:
            values.update(kind=binding["kind"], jitter=binding.get("jitter", 0), jitter_hz=binding.get("jitter_hz", 8),
                          tap_ms=binding.get('tap_ms', self.profile['touch_motion']['tap_ms']))
        def apply(data):
            if binding["kind"] == "joystick":
                self.profile = with_joystick_geometry(self.profile, float(data["x"]), float(data["y"]), float(data["radius_x"]), float(data["radius_y"]))
                self.profile["joystick_options"]["opposite"] = data["opposite"]
                if data["radius_modifier"].lower() not in ("true", "false"):
                    raise ProfileError("半径修饰开关必须填 true 或 false")
                if data["radius_modifier"].lower() == "true":
                    self.profile["joystick_options"]["radius_modifier"] = {
                        "key": data["radius_key"], "scale": float(data["radius_scale"]),
                    }
                else:
                    self.profile["joystick_options"].pop("radius_modifier", None)
                if data["auto_sprint"].lower() not in ("true", "false"):
                    raise ProfileError("自动奔跑开关必须填 true 或 false")
                for field in ("sprint_forward_full", "walk_modifier"):
                    if data[field].lower() not in ("true", "false"):
                        raise ProfileError(f"{field} 必须填 true 或 false")
                if data["auto_sprint"].lower() == "true":
                    self.profile["joystick_options"]["auto_sprint"] = {
                        "key": data["sprint_key"], "delay": float(data["sprint_delay"]),
                        "extra_y": float(data["sprint_extra_y"]), "ramp": float(data["sprint_ramp"]),
                        "forward_full": data["sprint_forward_full"].lower() == "true",
                    }
                else:
                    self.profile["joystick_options"].pop("auto_sprint", None)
                if data["walk_modifier"].lower() == "true":
                    self.profile["joystick_options"]["walk_modifier"] = {
                        "key": data["walk_key"], "scale": float(data["walk_scale"]),
                    }
                else:
                    self.profile["joystick_options"].pop("walk_modifier", None)
            else:
                move_binding(self.profile, key, float(data["x"]), float(data["y"]))
                self.profile["bindings"][key].update(kind=data["kind"], jitter=float(data["jitter"]), jitter_hz=float(data["jitter_hz"]),
                                                     tap_ms=float(data['tap_ms']))
        self._form(f"{key} 属性（归一化坐标/半径）", values, apply)

    def mouse_properties(self):
        mouse = self.profile["mouse"]
        values = {"origin_x": mouse["origin"][0], "origin_y": mouse["origin"][1], "sensitivity_x": mouse.get("sensitivity_x", mouse.get("sensitivity", .0003)), "sensitivity_y": mouse.get("sensitivity_y", mouse.get("sensitivity", .0003)), "left": mouse["bounds"][0], "top": mouse["bounds"][1], "right": mouse["bounds"][2], "bottom": mouse["bounds"][3], "edge_margin": mouse.get("edge_margin", 0), "look": str(mouse.get("look", True)).lower(), "invert_x": str(mouse.get("invert_x", False)).lower(), "invert_y": str(mouse.get("invert_y", False)).lower()}
        def apply(data):
            mouse = self.profile["mouse"]
            mouse["origin"] = [float(data["origin_x"]), float(data["origin_y"])]
            mouse["bounds"] = [float(data[key]) for key in ("left", "top", "right", "bottom")]
            for key in ("sensitivity_x", "sensitivity_y", "edge_margin"):
                mouse[key] = float(data[key])
            for key in ("look", "invert_x", "invert_y"):
                if data[key].lower() not in ("true", "false"):
                    raise ProfileError(f"{key} 必须填 true 或 false")
                mouse[key] = data[key].lower() == "true"
        self._form("视角参数（黄色框为 bounds；布尔值填 true/false）", values, apply)

    def save(self):
        try:
            if self.persist is not None:
                saved = self.persist(self.profile)
            else:
                saved = save_profile(self.profile_path, self.profile, expected_revision=self._revision)
        except (ProfileError, ValueError, TypeError, OSError) as exc:
            messagebox.showerror("保存失败", str(exc), parent=self)
            return
        self.profile = saved
        if self.on_save:
            self.on_save(saved)
        self.destroy()
