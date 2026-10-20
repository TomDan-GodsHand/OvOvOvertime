# OvOvOvertime — 加班时长小助手

致远 A8（V9）OA 考勤明细 → 按固定口径计算加班 → 界面查看 / 导出 CSV 的桌面小工具。
软件名：**加班时长小助手**，发布产物 `dist/加班时长小助手.exe`（单文件、无运行时依赖）。

本地界面截图 `assets/screenshot.png` 含真实考勤展示，仅保存在本机，不纳入 Git。

> 截图是真实 OA 的当前周期（2026-09-26 ~ 2026-10-25）数据：加班合计 9.0h、加班天数 7 天。
> 10 个真实周期的回归基准：**加班 160.0h（其中休息日 6.0h）、可扣减请假 31.0h、扣除后 129.0h**。

## 1. 功能

| 功能 | 说明 |
|---|---|
| 登录 | 账号密码自动登录（A8 前端 DES 签名）；也可粘贴 Cookie |
| 周期 | 按 OA 考勤周期（上月 26 日 ~ 本月 25 日）选起止，默认当前周期 |
| 拉取 | 逐周期调用考勤查询接口，带进度；会话到期自动重登一次 |
| 明细 | 日期 / 星期 / 类型 / 班次 / 上班 / 下班 / 加班 / 请假 / 备注 |
| 汇总 | 工作日加班 / 休息日加班 / 合计 / 请假 / 扣除后 / 加班天数 / 最晚下班 |
| 导出 | 点「导出 CSV」时弹**系统「另存为」对话框现场选路径**；明细 + 汇总两个文件 |
| 规则 | **全部固定，不可配置**（见 §4）；设置页只填连接信息 |

## 2. 构建

```powershell
cd OvOvOvertime
cargo build --offline --release
# 产物：target\release\OvOvOvertime.exe

# 生成发布产物（自动复制并改名）：dist\加班时长小助手.exe
powershell -ExecutionPolicy Bypass -File package.ps1
```

- **必须带 `--offline`**（本机 HTTPS 出网故障，依赖只能走本地 cargo 缓存）。
- 测试：`cargo test --offline`。
- exe 里嵌入了图标、版本信息（资源管理器「属性」显示产品名）和 `asInvoker` 清单（不申请管理员）。

### 2.1 依赖说明

| 依赖 | 选择 | 原因 |
|---|---|---|
| `eframe` | 关闭默认 features，只开 `glow` + `default_fonts` | 默认后端 wgpu 体积大；glow 足够画表格 |
| `ureq` | 关闭默认 features（不带 TLS） | OA 是内网 `http://`，关掉 TLS 不依赖 rustls/ring（ring 需要 MSVC C 编译器，本机会报 D8050） |
| `image` | 只开 png | 解码窗口图标；本来就在 eframe 依赖图里 |
| `embed-resource`（build 依赖） | 3 | 嵌入 exe 图标/版本信息/清单；失败只警告不阻断 |
| 文件对话框 | 直接调用 comdlg32 `GetSaveFileNameW`（手写 FFI） | 不引入 `rfd` 等新 crate |

## 2.2 登录方式（二选一）

### A. 账号密码（推荐）

「设置」→ 密码登录 → 填 OA 工号与密码 → 保存。
密码用 Windows DPAPI 加密后存本机配置（只有当前 Windows 用户能解开），不写日志、不进 CSV。

### B. Cookie

浏览器登录 OA 后按 F12 → **Network** → 任意请求 → **Request Headers** 里的 `Cookie:` 整段复制；
也可以从 **Application → Cookies → http://oa.mikoptik.cn:7777** 复制 `JSESSIONID` 的值。

粘贴时支持三种形态（保存时自动规范化）：

1. 整段请求头：`JSESSIONID=abc; ts=123; login_locale=zh_CN`
2. 开发者工具的「名称/值」表格（制表符 + 引号，空值也行）：

   ```text
   JSESSIONID	"16C5D8AA..."
   loginPageURL	""
   ts	"1792404832070"
   ```

3. 每行一个 `name: value` / `name=value`

`JSESSIONID` 是 HttpOnly，地址栏 `document.cookie` 看不到。会话过期时重新抓一次粘贴即可。

## 3. 配置

**只保存连接信息**（服务器 / 登录方式 / 账号 / 密码密文 / Cookie）和上次查询区间；计算规则不写配置。

路径优先级：

1. 环境变量 `OVERTIME_TRACKER_CONFIG` 指定的文件；
2. `%USERPROFILE%\.config\overtime-tracker\config.json`（默认）；
3. `%APPDATA%\overtime-tracker\config.json`（旧版本位置，可兜底）；
4. `<exe 目录>\config.json`（最后兜底）。

读取找第一个存在的；保存按顺序试第一个能写的（防止某些机器 AppData/.config 权限异常导致存不了）。
实际写入位置会显示在设置窗口和底栏。旧配置里的 `rules` 等字段会被自动忽略。

```json
{
  "server": "http://oa.mikoptik.cn:7777",
  "auth": { "mode": "password", "username": "示例工号", "password_enc": "dpapi:<base64>", "cookie": "" },
  "last_range": { "start_year": 2026, "start_month": 10, "end_year": 2026, "end_month": 10 }
}
```

> 不要用「以管理员身份运行」：配置路径和 DPAPI 凭据都绑定当前用户。

## 4. 计算口径（固定）

| 项 | 规则 |
|---|---|
| 工作日/休息日 | **只看 OA 的 `is_holiday`**（`"0"` 工作日含节假日调休上班日；`"1"` 休息日含法定节假日），不用星期几判断 |
| 工作日加班（含调休上班日） | `max(0, 下班 - 18:00)`：只有 18:00 之后算加班 |
| 休息日加班（普通周末/法定节假日） | 按**真实在岗时长**算：`下班 - 上班`，扣掉午休 12:00–13:00 和晚饭 17:30–18:00（只扣实际覆盖部分） |
| 取整 | 按 **30 分钟**向下取整 |
| 打卡来源 | `sign_datetime`（epoch 毫秒）或文本形式 `最早打卡:12:18` / `最晚打卡:19:35` |
| 加班单 | **不参与统计**（`overtimeDatas` 只是申请调休额度用；没申请加班单的加班也照算） |
| 请假统计 | 解析 `leaveDatas[].work_time_context`；出差/公出不算请假 |
| 请假扣减 | **只扣「调休假」**；年假/丧假/事假/病假只展示不扣减 |
| 整日请假 | **计入扣减**（当天无打卡也算） |
| 扣除后 | `加班合计 - 请假合计`，**允许负数**（不截断） |
| 跨夜 | 下班早于上班视为次日（文本打卡同理），次日凌晨照常算 |

## 4.1 与设计文档的差异

1. 休息日**保留**设计文档 §9.3 的「真实在岗时长扣午休/晚饭」；只有调休上班日（`is_holiday="0"`）按工作日 18:00 起算。例：普通周末 09:00–20:00 → 660−60−30 = 570 分钟 = **9.5h**。
2. 加班统计不依赖加班单；设计文档假设「加班单仅展示」是对的，但漏了休息日加班打卡是**文本形式**。
3. 请假只扣调休假、整日请假计入、净加班允许负数——按使用者确认的最终口径。
4. 因此回归基准由设计文档 §9.7 的 154.0 / 0 / 7.0 / 147.0 变为：
   **160.0 / 6.0 / 31.0 / 129.0**（加班 / 休息日 / 请假 / 扣除后）。
   其中休息日 6.0h 来自 2026-01-31（周六）文本打卡 12:18–19:35（437−42−30=365 分钟），
   正好与 OA 加班单申报的「加班 6.0小时」一致。

## 5. 测试

```powershell
cargo test --offline
```

| 测试文件 | 内容 |
|---|---|
| `tests/crypto_test.rs` | MD5 RFC1321 向量、DES 标准向量、CBC/PKCS7、与 OA 页面原版 CryptoJS 双向互操作 |
| `tests/regression_test.rs` | 10 个真实周期逐周期比对（160.0 / 6.0 / 31.0 / 129.0）；抽查关键日期与文本打卡 |
| `tests/api_unit_test.rs` | 登录 seed 提取、Set-Cookie 解析、表单编码、错误映射、Cookie 粘贴规范化、DPAPI 往返 |
| `tests/csv_test.rs` | BOM、表头、RFC4180 转义、数字格式、目录创建 |
| `tests/pipeline_test.rs` | 端到端：fixture → 规则 → 汇总 → CSV，校验文件名、BOM、行列数、负数净额 |

规则引擎/配置/日期/模型/界面另有单元测试。离线验证：**101 个测试通过，3 个真实 OA 联调测试默认跳过**。

`tests/fixtures/` 里的 10 个周期 JSON 来自真实接口回放，**已脱敏**（姓名/工号/人员 id 等替换，日期与打卡保持原样）。

### 5.1 离线调试（无 OA 网络时看界面）

```powershell
$env:OVERTIME_TRACKER_FIXTURES = (Resolve-Path .\tests\fixtures).Path
.\target\release\OvOvOvertime.exe
```

另可设 `OVERTIME_TRACKER_AUTOFETCH=1` 让启动后自动拉取一次（截图即这样生成）。

### 5.2 真实 OA 联调（已做，2026-10-20）

- 密码登录（真实账号）→ 取数成功；Cookie 模式同样可用。
- 当前周期（2026-10）：**9.0h / 0 / 9.0 / 0 / 9.0，加班 7 天，最晚下班 19:45**。
- 2026-02 周期：工作日 12.0 + 休息日 6.0（1/31 文本打卡 12:18–19:35）= 18.0h；可扣减请假 16.0h（2/14、2/24 整日调休）→ 扣除后 **2.0h**。
- 2026-05 周期：加班 8.0h，请假只扣调休假 8.0h（丧假/年假不扣）→ 0.0h。

复跑（只读）：

```powershell
$env:OA_TEST_USER = "工号"; $env:OA_TEST_PASS = "密码"
cargo test --offline --test real_oa_test -- --ignored --nocapture
```

### 5.3 CSV 导出

- 点「导出 CSV」→ 系统「另存为」对话框选路径；汇总文件自动写到同目录（`加班明细_*` → `加班汇总_*`）。
- 编码 UTF-8 with BOM、CRLF、RFC 4180 转义，Excel 双击不乱码。
- 明细 12 列：日期、星期、日期类型、班次、上班打卡、下班打卡、在岗时长(h)、休息扣除(h)、加班时长(h)、请假时长(h)、请假类型、备注。
- 汇总 8 列：考勤周期、工作日加班(h)、休息日加班(h)、加班合计(h)、请假合计(h)、扣除请假后(h)、加班天数、最晚下班（一个周期一行）。

## 6. 目录结构

```
OvOvOvertime/
├─ Cargo.toml
├─ build.rs                  # 图标 + 版本信息 + manifest
├─ package.ps1               # 构建并生成 dist\加班时长小助手.exe
├─ allow-firewall.ps1        # 可选：加防火墙出站放行规则（需管理员）
├─ assets/                   # icon.png / icon.ico / app.rc / app.manifest / screenshot.png
├─ src/
│  ├─ main.rs                # 入口：字体 + 窗口图标 + eframe
│  ├─ app.rs                 # egui 界面：拉取 / 汇总 / 明细 / 导出
│  ├─ api.rs                 # 登录 / 取数 / 401 自愈 / Cookie 规范化
│  ├─ model.rs               # 接口 serde 模型 + 文本打卡解析
│  ├─ rules.rs               # 加班规则引擎（固定口径）
│  ├─ csv_export.rs          # CSV 导出（弹窗选路径）
│  ├─ config.rs              # 配置读写（只存连接信息）
│  ├─ dates.rs               # 手写日期运算 + epoch→本地时间
│  ├─ dpapi.rs               # Windows DPAPI 凭据保护
│  ├─ file_dialog.rs         # 原生「另存为」对话框（Win32 FFI）
│  ├─ fonts.rs               # 中文字体探测加载
│  └─ crypto/                # MD5 / DES / A8 登录签名（手写）
├─ examples/dump_cycle.rs    # 诊断：抓一个周期打印明细/汇总
└─ tests/                    # 单元与回归测试 + fixtures
```

## 6.1 Windows Defender 提示怎么办

本软件是**未签名的自编译 exe**，Windows 会比商业软件更警惕：

| 弹窗 | 原因 | 处理 |
|---|---|---|
| **Windows Defender 防火墙**「已阻止此应用的部分功能」 | 首次联网访问 OA | 勾选「专用网络」允许；或管理员运行 `allow-firewall.ps1`（只加出站放行） |
| **Windows 已保护你的电脑**（SmartScreen） | 未签名 / 带「来自 Internet」标记 | 点「更多信息 → 仍要运行」；或右键属性「解除锁定」 |
| **Defender 防病毒「发现威胁」** | 未签名小工具被 ML 启发式误报 | 加排除项，或提交 <https://www.microsoft.com/en-us/wdsi/filesubmission> 复核 |

程序行为（可审计）：只访问配置里的 OA 地址、只调用考勤查询接口；不监听端口；无自更新、无开机自启；密码只存 DPAPI 密文。

「未知发布者」的根因是没有代码签名证书。exe 已嵌入 `asInvoker` 清单，不会弹 UAC 提权；SmartScreen 只能靠签名/信誉解决。

## 7. 已知限制

- 只支持 `http://` 的 OA 地址（原因见 §2.1）；需要 https 时要打开 TLS 并解决本机 C 工具链问题。
- 原生「另存为」对话框只在 Windows 实现；其它平台会直接导出到 `<exe 目录>/exports`。
- 只统计当前登录人（接口支持查他人，未做多人界面）。
- 依赖 OA 的字段语义（`is_holiday`、`sign_datetime`/文本打卡、`leaveDatas`）；OA 升级改字段时需要重新核对口径。