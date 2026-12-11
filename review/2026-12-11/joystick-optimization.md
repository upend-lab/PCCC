# 雷电式摇杆优化记录

已修改当前用户配置和默认模板，保留原有坐标、普通按键、视角设置及已有左 Shift 半径修饰键。

当前用户操作：WASD 移动；W 连续前推 0.45 秒后在 0.12 秒内平滑上推额外 0.06 画面高度；WA/WD 奔跑补偿前推量；右 Shift 按住以 0.4 倍摇杆半径慢走且暂停自动奔跑；松开慢走重新计时；左 Shift 保留 1.8 倍半径。反向同时按住采用后按优先。

这些数字是本项目调校默认值，并非从雷电配置导出的官方参数。参考资料：https://www.ldmnq.com/forum/47092.html 、https://www.ldmnq.com/forum/91090.html 。未连接手机验证游戏实际跑速阈值。

编辑器新增「雷电式摇杆」「摇杆手感」，一键应用支持撤销和保存。慢走键优先选择空闲 RSHIFT，其次 F6～F10。默认模板已有通用 SHIFT 普通按钮，因此模板的慢走键是 F6；实际用户配置慢走键是 RSHIFT。

实现与验证：
- mapping.py：新增 walk_modifier、auto_sprint.forward_full；慢走优先；抬键重置；tick 补发未成功入队的摇杆目标或 UP。
- event_scheduler.py：关键事件容量溢出终止会话并报告，避免静默淘汰已接受的最终方向 MOVE 后仍报告健康；普通 MOVE 合并保留。
- 106 项针对性摇杆、映射、几何编辑和调度器测试通过。
- 296 项非交互回归测试通过，含控制器、传输、按键、坐标、抖动、配置、视频参数和编辑器模型。
- selftest.py 通过。
- 应用及截图编辑器启动冒烟测试通过；使用实际用户配置打开十七项摇杆参数表单通过，窗口请求尺寸 888×420。
- 整套 discover 曾停滞并终止，未宣称全套图形测试通过。
- 视频 GUI 的 TemporaryDirectory 创建目录后，写入和清理产生 PermissionError。复查一致。权限诊断脚本被 PowerShell 脚本执行设置拦截，尚未执行、未改变权限、未产生权限恢复报告。该环境问题未修改产品代码规避。

回滚：user-data/profiles/default.json.bak 和 profiles/default.json.bak 保留应用方案前的配置。joystick-before 目录保留本轮修改前核心源码和布局配置；joystick-optimization.diff 保存核心源码差异（不含子代理修改的调度器）。
