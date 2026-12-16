# 架构总览

macEverything 的引擎架构:自建全盘文件名索引,不走 Spotlight。本文是**实现态**的架构说明;设计决策的完整推导过程见 `specs/v1-core/tech.md`(6 个 ADR)与 `specs/v2-ui/tech.md`(v2.0 图形界面,ADR-7/8)。

## 总体结构

```
┌──────────────────────────────────────────────┐
│  macEverything.app(v2.0 GUI,eframe/egui)     │
│  悬浮条(⌥Space)/ 完整窗口(⌥⇧F)/ 托盘         │
│  全局热键 / 开机自启 / 引擎定位与拉起        │
└────────────────────────┬─────────────────────┘
                         │  crates/client(共享客户端承载层)
                         │  Unix socket · 长度前缀 JSON
┌────────────────────────▼─────────────────────┐
│  macEverything start(daemon)                 │
│  ┌────────────────────────────────────────┐  │
│  │  engine(纯逻辑库)                      │  │
│  │   扫描 → 索引 → 查询                   │  │
│  │   FSEvents → diff → 索引               │  │
│  │   落盘(mmap 同构布局)                  │  │
│  └────────────────────────────────────────┘  │
└──────────────────────────────────────────────┘
```

五个 crate:

| crate | 职责 | 关键模块 |
|---|---|---|
| `engine` | 全部业务逻辑,可独立测试 | entry / arena / index / query / scanner / persist / fsevents / watcher / reconcile / config |
| `protocol` | 协议契约(唯一真相:v1 从 cli 迁出,ADR-7) | 消息类型 / 编解码 / 校验 / 版本 |
| `client` | 客户端承载层(唯一行为真相:v1 从 cli 迁出,ADR-7) | DaemonPaths / 连接 / stat_rows / 状态常量 / 离线降级 |
| `cli` | 引擎宿主与命令行 | daemon(宿主)/ args(参数解析·排序换算·数据目录优先级)/ json(--json 输出)/ main |
| `app` | 图形界面(GUI,v2.0) | main(启动编排)/ session(查询会话)/ ui(双视口)/ platform(平台补丁)/ hotkey / tray / autostart / single_instance / engine_launcher / cli_install(命令行工具安装) |

应用内更新:`update/`(清单 v2、状态机、安装资格、worker) + `platform/mac_update.rs`(下载、SHA-256、签名校验、原子交换) + `ui/update_window.rs`;发现新版本后在悬浮条下沿与完整窗口标题栏提示,下载校验后原子换包并重启。

## 六大设计决策(实现态摘要)

### 1. 扁平索引 + 双名称池

百万条目的内存布局:

```
entries: [Entry; n]        24B/条:display 偏移/长度、match 偏移/长度、父条目号、标志位
display_arena: [u8]        原始文件名(展示与 full_path 用)
match_arena:   [u8]        NFC 归一 + 小写折叠后的文件名(匹配用,零拷贝直扫)
path_pool:     [u8]        目录完整路径(仅目录;path: 查询直扫,不做百万次路径拼接)
path_offsets:  [(u32,u32)] 按条目号全量对齐(目录真值,其余占位)
```

- **删除 = 墓碑位**(不移动数组,父指针稳定);墓碑占比 >20% 或 arena 孤儿字节 >32MB 触发整理(重建)。
- 目录改名级联重写子树路径池;`compact` 双阶段重建(先修父指针,再建路径池)。
- 遍历用深度拓扑排序保证「父条目号先于子」——并行扫描的分片交织不破坏不变量。

### 2. 查询:锚定子串序列 + Finder 预编译

语法在解析期编译为「锚定子串序列」(`*.pdf` → `[.pdf]`+尾锚;`报告?` → `[报告+QMARK]`),`path:`/`case:`/`whole:` 是轮级开关。

**关键优化**:`memchr::memmem::find` 每次调用重建 Finder(needle 预处理),百万条目逐条调用是主开销(实测 P99 51ms)。`CPattern` 在查询入口把每段编译为 `Finder::into_owned()`,块内只做 SIMD 扫描——**P99 3.6ms**。

- 并行:`rayon` 分块过滤,主线程 `select_nth_unstable` 取 top-limit(不做全量排序)。
- 打分:前缀命中 3 > 词边界 2 > 子串 1,同级按名长;total 为截断前全量命中数。
- 大小写不敏感覆盖整个 Unicode(折叠形态入 match arena);`case:` 走 display 侧 NFC 直通零拷贝。
- 耗时口径:仅匹配 + 排序;结果行的大小/修改时间按需 stat,不计入。
- 查询侧拼音展开(`crates/engine/src/pinyin.rs` + `CPattern.pinyin`):纯字母词(可含 `'` 分段)切分为音节序列,展开为读音前缀字符集,在名称上做连续字符匹配;仅单段纯字母词(非 wildcard、非 `case:`/`whole:` 轮)启用,`path:` 恒不展开;反查表懒构建、常驻约 400KB,索引与落盘无变化。细节见 `docs/specs/pinyin-search/tech.md`。

### 3. 落盘:内存布局镜像 + mmap 零反序列化

索引文件 = header(magic/版本/条目数/last_event_id/扫描根/排除列表/三池长度)+ 三池字节区 + path_offsets + **4 字节对齐填充** + entries 数组。布局与内存同构,加载即 `mmap` + 裸转型,**零反序列化,冷启动亚秒**。

- 写入 = 临时文件(pid+序号唯一名)+ fsync + `rename` 原子替换;崩溃/断电不损坏既有索引。
- 并发落盘由 daemon 的 `flush_lock` 串行化 + tmp 名唯一化双保护(曾实测并发写互相踩踏损坏索引)。
- 损坏/版本不识别 → 弃用重建,不中断服务。

### 4. FSEvents 直调:事件只当信号,目录 diff 才是真相

`notify` 封装不暴露 `sinceWhen`,engine 直调 FSEvents C API(unsafe 集中于 `fsevents.rs`,17 处全配 SAFETY):

- **事件语义不可信**(改名可能只报单边、事件可被合并丢弃)——收到任何事件只当「门铃」,重读该目录与索引 diff,以磁盘为唯一真相。
- **目录级事件**:建流不设 `FileEvents`(`fsevents::DIR_EVENTS`);FSEvents 仍按文件操作逐条上报,但 `path` 是变更所在目录,正是 diff 管线需要的粒度。实测该 flag 不减少事件量(8 万次文件操作 ≈ 8 万条事件),减少事件量不可依赖它;事件路径到 diff 目标的解析见 `daemon::event_dir`(非目录路径退回父目录)。
- **回调热路径**:风暴期回调按事件计费。转换缓冲必须提到循环外复用并优先走 `CFStringGetCStringPtr` 零拷贝——旧实现每条事件在栈上开 4KB 并清零,10 万事件即 320MB memset,实测 10 万事件压力下丢弃标记从 2 条降为 0。
- **丢弃归因**:`drop_reason()` 拆出 `must_scan`/`user_dropped`/`kernel_dropped`/`ids_wrapped`;每次触发记录 flag、事件 ID、路径与流来源。60s 汇总一行 `事件统计: events/drops`(按位分列),空闲窗口不出行。
- **停机重放(mac 版 USN)**:落盘记录 `last_event_id`;重启以它为 `sinceWhen` 从系统事件日志位置重放停机窗口事件,秒级补齐。
- **兜底**:spike 实证「过旧 sinceWhen 无可观测信号」——重放零事件且停机 >48h(可配)一律转全量重扫(保守判定器,不赌信号);收到丢弃类标记或流断开同样降级。
- **丢弃去抖**:丢弃标记不再当场触发重扫——风暴期间重扫会与事件风暴互相加剧(重扫占 CPU/IO → 更多事件被丢 → 又一次重扫)。登记待命,事件安静 2s 后执行一次;持续风暴超过 60s 强制执行;触发后仍有 30s 冷却。重复丢弃不刷新待命起点。待命按**丢弃事件 ID** 记账:重扫提交水位 `floor` 后只核销 ID ≤ floor 的待命(ID 更大的发生在扫描窗口内,保留);抢锁失败时待命不丢,按 500ms 节流重试。实测 8 万次文件操作的风暴:旧行为在风暴开始 1s 内就重扫,新行为只在风暴结束后重扫一次。
- 拆除序列(Stop/Invalidate/Release)全部在流所属 runloop 线程执行(跨线程 Invalidate 实测 SIGTRAP)。

### 5. 并行扫描:work-sharing + 分片聚合

- 共享目录队列 + 线程本地分片(无逐条全局锁),活跃线程 = 物理核。
- 聚合:深度拓扑排序 + 两轮法(先目录后文件),路径集合确定、与串行全等(测试钉)。
- 排除语义双形态:绝对路径前缀(`~/Library`)+ 相对名组件匹配(`node_modules` 任意层级);首扫/增量/daemon 补链三条路径共用同一判定。
- 根条目名 = 扫描根完整绝对路径(结果路径可直接使用)。

### 6. 增量管线:批处理 → diff → 落盘节流

```
FSEvents 回调(专用线程 runloop)
   └─ 事件路径 → 父目录 → DirBatcher(100ms 静默窗去重)
        └─ drain → 每目录 apply_dir_diff(读磁盘 vs 索引,增/删/改名)
             ├─ 变更计数 / Overlay 规模 → 达阈值才合并落盘(无定时落盘)
             ├─ 新目录 → dir_map 局部更新
             └─ 新增目录子项 → 入队继续 diff(逐层下钻,直到新增子树闭合)
```

- **新增目录下钻**:目录级事件只报「变更所在目录」,rename/move 进来的目录不会得到指向自身的
  事件——父目录 diff 只把它收成一个条目,内容没有任何事件可依。故 diff 产物里的新增目录
  (以本次 diff 前的子项集判定,含文件→目录翻转)全部入队继续 diff
  (`docs/specs/rename-descend/tech.md`)。常规 mkdir/解压这些目录本就有自身事件,同批去重后无净增量。
- **补链**:事件风暴下子目录事件可能先于其父目录 diff 到达——miss 时从最近已索引祖先逐级向下补 diff。
- **重放追平**:HistoryDone 标记前强制 drain 全部 pending 事件再置「就绪」(否则就绪早于索引追上)。
- 排除目录不入 listing(防增量把首扫排除的子树拉回索引)。

## v2.0 增补:图形界面(实现态摘要)

设计推导见 `specs/v2-ui/tech.md`(ADR-7/ADR-8);逐项实测与终验收记录见 `specs/v2-ui/poc-results.md`。

### 层结构:app 是第二个客户端,不内嵌引擎

- 单 daemon 模型不变:app 与 CLI 同为 daemon 的客户端;app 依赖 engine 经 client 承载层发生(排序键等纯逻辑复用)。
- **双视口**:ROOT 视口 = 完整结果窗口;第二视口 = 悬浮条,采用 **deferred + 常驻**(独立渲染 pass——主窗被完全遮挡/不在当前 Space 时悬浮条照常工作;隐藏走 `orderOut` 不销毁,窗口唯一销毁点 = 进程退出)。
- **设置页**:5 个顶部图标标签(通用/索引/高级/实验/关于)+ 每页卡片;标签栏自绘图标;`active_tab` 为运行期状态。
- 查询会话在 UI 侧纯逻辑化(防抖 60ms + 代际号防闪回 + 六态状态机);UI 线程不做阻塞查询(工作线程 + mpsc 回投,按代际丢弃旧响应)。

### ADR-7:协议与客户端承载层提升为共享 crate(protocol + client)

App 需要与 CLI 同款协议与客户端行为(连接 / 按需 stat / 离线降级 / 状态常量),照搬即复制且双漂移(契约与行为两处真相)。定案:提升为 `crates/protocol`(纯契约,零业务依赖)+ `crates/client`(客户端承载层);cli 与 app 共用,engine 零业务改动(仅 query 排序扩展)。

### ADR-9:索引驻留 = mmap Base + 内存 Overlay(替代全量物化)

旧实现冷启动 `materialize()` 把索引全量拷进堆(1.4M 条目 ≈113MB),增量全程堆驻留。定案:**常驻 = mmap Base(clean file-backed 页不计 phys_footprint)+ 小内存 Overlay**;落盘时 Base+Overlay 合并写条目流、remap 新 Base、清 Overlay。

- **Overlay**:`overlaid`(被 diff 目录的 base 号集)+ `anchors`(base 号 → overlay 内 anchor)+ 自有小 Index;子项全集单一真相只存 overlay index。
- **查询屏蔽**:Base 命中经纯条目号链 `valid(e)` 判定(零字符串比较,排除大小写/Unicode 形态差异导致的漏屏蔽)——E 的父 P 在 overlaid 中则以 anchors 是否含 E 裁决,否则递归上溯;遇「有 anchor 不在 overlaid」终止为有效。
- **合成视图**:两段稠密拼接(base 全段 + overlay 全段),`entry_segments` 契约要求有序无缝覆盖 0..N−1;`parent_idx` 负责 overlay 号 → 合成号重映射(query 的 dir_hits 按下标消费)。
- **换 Base 必重建 dir_map**:flush/重扫替换 holder 后立即 `rebuild_dir_map`(原子安装:同一 holder 写锁内提交 holder+map)——漏做会让旧号命中新索引无关条目,产生副本风暴(实测 23 次背靠背合并 flush、索引 2.4M 条膨胀、daemon 挂起)。
- **腐化自愈**:合并写遇到账本腐化(死父/未留存父)拒绝写出并触发全量重扫(ADR-5 一致性闸门的延伸);启动时按采样判毒(ENOENT 占比 >20%)主动重扫。
- **落盘不按时间触发**(flush-on-demand):单次合并落盘把整份索引写两遍,定时触发的写入量与运行时长成正比。运行期只由变更量(3 万条)与 Overlay 规模闸触发;异常退出靠会话标记 `daemon.running` 识别,下次启动全量重扫。

### ADR-8:悬浮条 = eframe/egui 单栈 + 运行期 NSPanel 改类

跨 Space(含他人全屏)、浮动级别在 winit 公开 API 无路径(PoC-1 实证:普通 NSWindow 四种组合全部失败,外证 tauri#11488)。定案:eframe 单技术栈 + 运行期 `object_setClass` 把 winit 窗口换成自定义 NSPanel 子类。生效组合**五要素缺一不可**:

1. 自定义子类覆写 `canBecomeKeyWindow` → true(裸 NSPanel 跨 Space 可,但收不到键盘)
2. `setStyleMask(原 mask | NonactivatingPanel)`(跨全屏硬条件)
3. `setLevel(Floating)`
4. `setCollectionBehavior(CanJoinAllSpaces | FullScreenAuxiliary)`
5. 显示走 `orderFrontRegardless` / `makeKeyWindow`(成 key 而不夺前台)

两必带补丁:a) 改 styleMask 后补 `makeFirstResponder(contentView)`(否则键盘链路断);b) 关窗前还原窗口类(否则 winit drop → `panic in a function that cannot unwind` abort;视口常驻形态下还原点收敛到进程退出 `on_exit`)。unsafe 集中于 `crates/app/src/platform/mac.rs` 单模块。

配套实现要点(均源码级实证,详见 poc-results):

- **显示路径 native**:唤起必须走主线程 `orderFrontRegardless` + `makeKeyWindow`——eframe 对不可见窗口的跨线程唤起有 100ms 硬节流(`native/run.rs` 源码),winit `Visible(true)` 路径对外中位 117ms 破红线;native 路径对外可见中位 16.7ms,且与「不夺前台/跨全屏」本就同路。
- **热键动作主队列直调**:⌥Space/⌥⇧F 命中后经 `DispatchQueue.main` 在主线程序直调动作(与帧内同一份实现),不等帧——产品形态两窗皆隐,帧路受同一节流(实测旧路径 155ms);直调拿不到共享锁时入兜底队列由帧内消费,不静默丢。
- **切 Space 失焦豁免**:失焦沿 → 宽限期 800ms 待决 → Space 变更通知按「锚失焦时刻」判(实测通知多晚于失焦 265~550ms,曾漏判);点击导致的失焦经鼠标键状态当帧判出、立即隐藏。
- **主题跟随自建探测**:改类断掉 winit 的主题 KVO(`NSKVONotifying_WinitWindow` 被移除),改为渲染帧查询系统外观(`NSApp.effectiveAppearance`),仅在悬浮条可见期按节流检查。
- **排帧纪律**:只在悬浮条可见期排帧(含主题检查);全隐藏期不排帧,事件循环回 `Wait`——隐藏态 CPU 0% 的机制。

### 保存面板目录助手(浮层 = 第四视口)

- `panel_assist`:跨平台事件/屏蔽状态与「事件 + 状态 → 动作」决策纯逻辑;有效开关 = 设置开启 ∧ 辅助功能已授权。
- `panel_detector`:专用 runloop 线程 + 前台应用 AXObserver,识别保存/打开面板 = 快速信号(subrole 白名单 ∥ AXSheet 形态 ∥ 标准窗+标题精确命中面板名单)∧ 数量底线(可编辑框/按钮)∧ 结构指纹(位置侧栏名命中 ∥ 浏览容器≥3);换绑失败走常驻 timer tick 倒数自动重试(0.25s~4s 五档),绑定失败也扫描(Shown 只依赖 AX 读);事件经 mpsc 回投 UI。扫描三态中「存在其他 sheet」判 Unknown 而非 NoPanel——⌘⇧G 前往文件夹期间保存面板暂时不可见,误发 `Closed` 会清掉接线层 `handled`,跳转成功后浮层重现并清空输入(`no_panel_conclusive`,2026-11-06 实机)。诊断:`MCE_PANEL_AX_PROBE=<pid>` 一次性 AX 取证探针。
- `dialog_navigator`:跳转状态机与执行层——⌘⇧G 唤出「前往文件夹」后,按 AX 直设路径优先、剪贴板 ⌘V 降级;AX CF 层调用与合成键在后台线程执行。跳转基线在浮层唤起期后台预采集(`panel_baseline_collect`:窗口集 + 可写输入框集),Go-to 候选必须落在基线后的新窗口,旧窗口内的文件名框一律排除,避免字段引用重建导致误覆盖;回车后直接消费,避免同步 AX 树遍历(~80ms)。浮层请求经 `dispatch2::DispatchQueue::main().exec_async` 在绘制 pass 结束后执行「原生隐藏 + 启动跳转」:既绕开 ROOT 隐藏窗口 100ms 重绘节流,又保证 `orderOut` 不在浮层自身重绘回调内(否则宿主面板拿不回键盘焦点,⌘⇧G 落空,2026-11-06 实机)。
- 浮层视口(deferred + 常驻):按面板 frame 定位,↑↓/点击选目录,↵/双击提交,Esc 按宿主 pid 屏蔽本次面板。跳转成功(Done)后浮层被动复现(`overlay_show_passive`:定位 + `orderFrontRegardless`,**不 makeKey**),输入/结果/选中保留,键盘焦点留在宿主保存面板(可继续输入文件名/保存);点击非 key 浮层会让本进程成为前台,二次跳转时 navigator 先激活宿主并用 AX 将保存面板 raise 为 main/focused,再发 ⌘⇧G。FellBack 显示「路径已复制」;Esc 关闭仍清空状态。

### 访达 ⌘X 剪切（实验）

- `finder_cut`：跨平台纯逻辑——相位状态机（Idle/Arming/Armed + 剪贴板代数）、键位分类（主线程用 `UCKeyTranslate` cmdKey 动作预解析 `KeyMap{cut,paste}` 写入原子，布局不可用回落 ANSI，启动/前台切换/输入源通知刷新；tap 线程只做键码比较）、HUD 时序与定位。
- `key_tap_mac`（与 ⌘L 锁屏共用）：访达 ⌘X 剪切路径只在访达前台启用；⌘X 吞掉并合成 ⌘C，主线程按剪贴板代数记「已剪切」；⌘V 吞掉并合成 ⌥⌘V，移动仍由 Finder 完成（⌘Z、冲突弹窗、鉴权均为原生）；Esc 取消并清空剪贴板（代数相符才清）。焦点判定在 tap 线程内同步查 AX（`AXFocusedUIElement`，0.1s 上限，`.cannotComplete` 按文本放行）；生效期持 `userInitiatedAllowingIdleSystemSleep` 抑制 App Nap。HUD 为原生 borderless NSWindow（HUDWindow 材质 + SF Symbol 剪刀），不抢焦点、不常驻；普通 NSWindow 不能进入他人全屏 Space，全屏访达下 HUD 可能不显示（已知限制）。
- 已知限制：图标不变淡（Finder 无接口）；只能键盘，Finder 菜单「粘贴」不受影响；父目录展开的子文件夹/标签父目录内粘贴失效（Finder 自身缺陷）；macOS 27 的 TIS 查询必须在主线程，因此键码表预解析而非逐键翻译。

### ⌘L 锁屏（实验）

- `lock_screen`：跨平台纯逻辑——触发判定（`lock_trigger`）、排除名单增删查（bundle ID 精确匹配）、确认门。
- 与访达 ⌘X 剪切共用 `key_tap_mac` 单一会话级 tap：`want = (finder_cut && 前台访达) || (lock_screen && 前台不在排除名单)`，`platform::key_hooks_sync(KeyHookConfig)` 主线程同步。锁屏路径不查 AX 焦点。
- 锁屏触发：`dlopen` 私有 `login.framework` 的 `SACLockScreenImmediate`（返回 0 = 成功）；不可用/返回非 0 回退合成系统 `⌃⌘Q`（`MCE_LOCK_FORCE_SYNTH=1` 可强制回退）。
- 设置：实验页第三行独立开关（默认关闭）+「排除应用」列表（默认空，`NSOpenPanel` 选 `.app`，写入 `settings.toml` 的 `[[lock_screen_excluded]]`）。

## v2.5 增补:CLI 集成(实现态摘要)

设计推导见 `specs/cli-integration-v2.5/design.md`。

- **数据目录覆盖**:解析优先级 `--data-dir` > `MCE_DATA_DIR` > `$HOME` 默认(`cli/args.rs`);env 为空/相对路径报错,不静默回落默认目录。目录 0700、`index.bin`/`config.toml`/`daemon.log` 0600;`start` 父进程预检目录可写后,给 spawn 的子进程显式回设 `MCE_DATA_DIR`。`daemon.sock`/索引/日志全部跟随目录——不同目录 = 不同实例。
- **App 拉起引擎固定目录**:`engine_launcher` spawn 时显式 `.env("MCE_DATA_DIR", paths.data_dir)`——外部同名变量(终端启动/`launchctl setenv`)不继承,App 永远连默认目录。
- **CLI JSON 契约**:`query/status --json` 输出 `schema_version = 1` 的单对象(`cli/json.rs`);字段、错误码与退出码(0/1/2)以 `docs/usage.md`「--json 输出契约」为入口。协议仅新增可选 `desc_echo` 回显,旧 daemon 缺省 `null`。
- **安装器**:`app` 的 `cli_install` 模块——登录 shell PATH 探测(`-lic` → `-lc` → 进程,超时终止进程组) + 分类状态机 + 原子安装/修复/卸载(只动自己装的符号链接,不覆盖其他来源);测试经 `test_fs` 注入文件系统,不触真实磁盘。

## 生命周期

### 冷启动(有落盘索引)

```
load_mmap 校验 → Shared 视图(立即可查)→ 建 dir_map → 清未挂载卷
  → [会话标记在 / 水位为 0 → 后台全量重扫(degraded)]
  → 建流(since = last_event_id)→ 重放(状态「补齐中」)
  → HistoryDone → 追平(状态「就绪」)→ 有未落盘变更(dirty > 0)则落盘一次
```

### 首扫(无/损坏索引)

`building` → 并行扫描(`~/` + `/Applications`,百万文件 ~1.5s)→ 落盘 → `ready` → 建流(`SINCE_NOW`)→ 增量。

### 状态四态

| 状态 | 语义 | 成本 |
|---|---|---|
| building | 首扫进行中 | O(全盘) |
| reconciling | 停机窗口重放中(期间旧索引可查) | O(停机变更) |
| ready | 稳态增量 | — |
| degraded | 兜底全量重扫中 | O(全盘) |

### 进程模型

- 单实例:socket 绑定 `EADDRINUSE` → connect 探测——连得上 = 已在运行;拒连 = 崩溃残留 stale socket,unlink 重绑。
- `start` 后台化(spawn 自身脱离终端);`stop` 经 socket 消息触发,**最终落盘完成后才响应**。SIGTERM/SIGINT 由监视线程转调同一条收尾路径(`shutdown::shutdown_persist`:等在途重扫 → 最终落盘 → 清会话标记 `daemon.running` → 删 socket);恢复未完成或卷操作在途时收尾不落盘、保留标记。
- 日志:stderr + 数据目录 `daemon.log`;每行带本地时间戳(`YYYY-MM-DD HH:MM:SS.mmm`);文件超 5MB 轮转,保留 3 份;完全相同的消息 10s 内折叠计数,目录级/连接级错误按 60s 键控限频;每次启动写一行会话边界(pid/版本/数据目录/根/水位),事件流每 60s 汇总一行 events/drops(按丢弃位分列)。空闲 CPU ≈0%(事件驱动;消费循环每 150ms、终止信号监视线程每 200ms 醒一次,只检查内存标志)。

### IPC 契约

Unix socket(数据目录 `daemon.sock`,0600)+ 4 字节小端长度前缀 + JSON;消息含协议版本字段;长度上限 1MB;exclude 路径须绝对。daemon 不在时的离线降级:query/status 直读落盘索引并标注「离线」,exclude/stop 报错提示。

## 性能实测

引擎口径(百万文件,Apple M5 + NVMe,`scripts/bench.sh`):

| 指标 | 红线 | 实测 | 余量 |
|---|---|---|---|
| 首扫 | ≤ 5s | 1.0-1.6s | 3-5x |
| 查询 P99 | < 10ms | 2.9-3.6ms | 3x |
| 增量可搜 | ≤ 500ms | 0.2-0.3s | ~2x |
| 落盘(63MB) | 不拖查询 | 0.05s | — |
| 停机重放(万级事件) | ≤ 2s | 0.03s | — |
| 完整性对拍 | 零差异 | parity 测试通过 | — |

拼音查询见 `docs/specs/pinyin-search/tech.md` §4(1M 条目、20% 中文名树、预热排除首查,与字面行同一数据集;常规树 P99 4.0ms)。

真实环境(123 万条目):5 个真实关键词查询全部 2.3-3.0ms;空闲 CPU 0%;引擎常驻 ~90MB(拼音查询前基线;首次拼音查询后 +约 400KB,进程内一份,daemon 多客户端共享)。

图形界面口径(v2.0 终验收,真实索引 127.8 万条目,release + ad-hoc 签名):

| 指标 | 红线 | 实测 | 判定 |
|---|---|---|---|
| 悬浮条唤起 | < 100ms | 真 ⌥Space 5 轮中位 **95.4ms**(4/5 达标);App 内链路 0.7ms,残量在系统热键投递 ~51ms 与 WindowServer 合成 | 达标(边缘) |
| 输入到结果 | < 150ms | 中位 **~67ms**(8 轮 59~71ms) | 达标 |
| 隐藏态 CPU | 0% | 12/12 采样 0.0%(两窗皆隐 60s,累计 +10ms) | 达标 |
| 界面常驻内存 | < 100MB | **136M(两窗皆隐基线)/ 138M(使用后)** | **未达标**(栈基线,见已知限制) |
| 引擎自动拉起 | ≤ 3s 可搜 | 冷启动全链:随包 CLI 拉起 + 真热键真键盘出结果 | 达标 |
| 界面侧增量可搜 | ≤ 1s | 新建文件 → 可搜 267ms | 达标 |
| 全链路六项 | — | 冷启动 / 增量 / 离线 / 二次启动唤起 / 归零 / 自启态 6/6 通过 | 达标 |

## 已知限制(如实挂账)

- `case: path:` 组合:路径侧恒折叠(case: 只作用于文件名侧)。
- `path:` 词不横跨目录段与文件名(文件侧「父路径 + 名称短拼」留待需求)。
- 非 UTF-8 文件名按 U+FFFD 替换收录(条目不丢,名称字节与磁盘非严格一致)。
- 冻结窗口:stop 后消费线程 ≤150ms 收尾期内的最后变更由下次启动重放兜底(最终一致)。
- 外置盘/网络盘不扫描;正则与 `size:`/`dm:` 过滤器属 v2 候选。
- **界面常驻内存 ~136MB**(超「<100MB」设计红线):两窗皆隐的基线即 136M,与窗口使用无关——eframe + glow + glutin(两 GL 上下文)+ 系统 CJK 字体回退的栈级足迹。降本方向(未实施):字体图集按需裁剪 / 单视口化 / glow→wgpu 对照。
- **遮挡态退化**:悬浮条被其他窗口完全遮挡时,输入到结果退化到 ~500ms(eframe 对遮挡视口跳过 ui pass,防抖帧不发);悬浮条正常可见时不受影响。修法候选:`App::logic` 也驱动悬浮条 tick(遮挡/隐藏下 logic 仍跑)。
- **离线不排序**:daemon 不在时完整窗口列头排序不生效(结果恒按匹配质量序);状态栏红字提示并提供「重启引擎」动作。
