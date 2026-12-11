# scrcpy 3.3.3 上游控制协议摘录

核验日期：2026-12-11（Asia/Shanghai）。以下为通过 web_fetch 取得的官方固定 tag 源码摘录，非完整源码镜像。仅用于静态协议对照；未在 Android 运行这些摘录。

来源：
- https://github.com/Genymobile/scrcpy/blob/v3.3.3/server/src/main/java/com/genymobile/scrcpy/control/Controller.java
- https://github.com/Genymobile/scrcpy/blob/v3.3.3/server/src/main/java/com/genymobile/scrcpy/control/PointersState.java
- 原始文本分别位于以上 URL 对应的 raw.githubusercontent.com 路径。

## Controller.injectTouch：触点回收条件

```java
pointer.setUp(action == MotionEvent.ACTION_UP);
```

`ACTION_UP` = 1，`ACTION_POINTER_UP` = 6。客户端直接传 6 时，此条件为 false。

## Controller.injectTouch：服务端生成多指动作和索引

```java
int pointerCount = pointersState.update(pointerProperties, pointerCoords);
if (pointerCount == 1) {
    if (action == MotionEvent.ACTION_DOWN) {
        lastTouchDown = now;
    }
} else {
    // secondary pointers must use ACTION_POINTER_* ORed with the pointerIndex
    if (action == MotionEvent.ACTION_UP) {
        action = MotionEvent.ACTION_POINTER_UP | (pointerIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
    } else if (action == MotionEvent.ACTION_DOWN) {
        action = MotionEvent.ACTION_POINTER_DOWN | (pointerIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
    }
}
```

因此控制协议客户端应发送原始 down=0、move=2、up=1，并交由服务端按 pointer id 维护索引；直接传裸 5/6 会绕开转换逻辑。

## PointersState：容量和回收

```java
public static final int MAX_POINTERS = 10;

private void cleanUp() {
    for (int i = pointers.size() - 1; i >= 0; --i) {
        Pointer pointer = pointers.get(i);
        if (pointer.isUp()) {
            pointers.remove(i);
        }
    }
}
```

`update()` 在准备本次事件后调用 `cleanUp()`。结合前述条件，输入动作 6 不会让服务端删除相应触点。多次按钮 tap 使用不同 pointer id 时可能耗尽服务端 10 指容量。

## 无视频控制 server 的坐标分支

```java
if (displayData != null) {
    point = displayData.positionMapper.map(position);
    // ...
} else {
    // No display, use the raw coordinates
    point = position.getPoint();
    targetDisplayId = displayId;
}
```

本项目独立控制 server 以 video=false 启动，因此不能直接把另一个视频 server 的编码帧尺寸当作通用设备坐标空间。当前无缩放参数时可能只有编码对齐造成的小误差；若后续添加 --max-size、裁剪或旋转，必须先显式建立视频→设备坐标变换。
