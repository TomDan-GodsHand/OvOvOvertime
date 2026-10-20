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
| 规则 | **全部固定，不可配置**（见 §4） |
| 更新 | 可关闭自动检查；手动检查本地/共享目录，确认后更新并重启 |

## 2. 构建与版本

本地打包默认离线，CI 使用在线 `--locked` 构建。Windows x86_64 需要 Rust MSVC 工具链、Visual Studio Build Tools（含 Windows SDK / rc.exe）和 PowerShell 7（`pwsh`）。首次使用需先在可联网环境下载依赖；本机依赖已缓存时可离线构建。

```powershell
cd OvOvOvertime
cargo build --offline --locked --release
# 普通构建：target/release/OvOvOvertime.exe
cargo test --offline --locked

# 默认离线打包，固定目标 x86_64-pc-windows-msvc
pwsh -File package.ps1
# 在线打包：允许 Cargo 下载锁文件中指定的依赖
pwsh -File package.ps1 -Online
# 包目录：dist/<版本>/OvOvOvertime-windows-x86_64.exe + update.json
# 兼容副本：dist/加班时长小助手.exe
```

程序的 `--version`、设置页和 exe 的版本字符串来自 Git，`Cargo.toml` 的 package version 仅保留开发基线，不作为发布版本：

- 干净工作区的 HEAD 正好对应规范 tag 时，版本为完整 tag，例如 `v1.2.3`、`v1.3.0-rc.1`。tag 的三段数字无前导零，各段不超过 65535，以适配 Windows 资源字段；预发布部分遵循 SemVer，数字标识符也不能有前导零。不接受构建元数据 `+...`。
- 无版本 tag 或显式使用 `-Development` 时为 `0.1.0-dev.g<12位Git哈希>`；有未提交/未跟踪修改时追加 `.dirty`。即使 HEAD 有正式 tag，脏工作区也只产生开发版本。
- 源码归档没有 Git/HEAD 时明确警告并回退为 `0.1.0-dev.archive`，禁止作为正式 release 打包。
- 多个版本 tag 指向同一 HEAD 时必须用 `-Release -Tag` 指明版本；打包脚本的 `-Tag` 必须搭配 `-Release`。`build.rs` 将版本通过 `OVOV_VERSION_TAG` 编入程序；不要手工设置此变量伪造版本。

Windows 数值资源和 manifest 使用 `MAJOR.MINOR.PATCH.0`（开发版为 `0.1.0.0`），资源字符串保留完整 tag/开发版本和预发布标识。资源模板生成到 Cargo 的 `OUT_DIR`，不改写源码。普通构建嵌入资源失败时警告；严格发布构建失败即停止。打包脚本还会核对产物内的 ProductVersion，拒绝旧 exe。

### 2.0.1 更新设置与安装

在顶栏「软件更新」窗口中可关闭启动自动检查，也可随时手动检查；发现新版后需确认安装。安装助手等待旧进程结束，保留备份、替换 exe，并沿用原工作目录重启；新版完成界面初始化后才清理备份，启动失败则恢复旧版。同一程序路径的更新互斥执行；磁盘程序已被另一实例更新时，旧实例必须先关闭重开。配置与登录凭据沿用原路径。安装失败可查看 `%TEMP%/OvOvOvertime-update-*/install.log`；系统临时目录不可写时，依次回退到 `%LOCALAPPDATA%/OvOvOvertime/updates/` 与程序目录 `.ovov-update-cache/` 下的同名临时子目录。

在更新窗口配置可访问的本地路径或 UNC 共享盘路径，例如 `\\fileserver\tools\releases`。程序支持以下两种布局，每个 manifest 与 exe 必须同目录：

```text
根目录布局：
更新根目录/
├─ update.json
└─ OvOvOvertime-windows-x86_64.exe

版本子目录布局：
更新根目录/
├─ v1.2.3/
│  ├─ update.json
│  └─ OvOvOvertime-windows-x86_64.exe
└─ v1.2.4/
   ├─ update.json
   └─ OvOvOvertime-windows-x86_64.exe
```

更新器读取根目录 `update.json` 和一层 `v*/update.json`，只推荐**高于当前版本的稳定 SemVer**。有多个候选时按版本高低选择，不依赖文件时间或目录字典顺序。正式共享盘更新包应来自 `v1.2.3` 这样的稳定 tag 构建；`v1.3.0-rc.1` 等预发布包和开发包用于验证，不向用户推荐更新。

更新 manifest 格式如下，`notes` 可省略，`sha256` 是 exe 实际内容的 64 位十六进制 SHA-256：

```json
{
  "tag": "v1.2.3",
  "asset": "OvOvOvertime-windows-x86_64.exe",
  "sha256": "<exe 的 64 位 SHA-256 十六进制值>",
  "notes": "本次更新说明（可选）"
}
```

程序从配置目录复制候选文件，通过 SHA-256 和 exe 格式校验后才启动系统 PowerShell 安装助手。SHA-256 用于校验文件内容，发布来源仍依赖可信的共享目录和访问权限。部署时**先复制 exe，最后复制 `update.json`**；也可先在更新根目录之外的临时位置复制完整版本目录，完成后再放入更新根目录，避免客户端读到半复制包。遇到内容不完整的包时，SHA-256 校验会拒绝安装。

### 2.0.2 Git tag、CI artifact 与手工部署

`.github/workflows/ci.yml` 在分支 push、`v*` tag push、PR 和手动 `workflow_dispatch` 时运行 Windows x86_64 测试、在线 `--locked` 构建及打包，并通过 `actions/upload-artifact` 保存 exe 和 `update.json`。工作流权限始终为 `contents: read`，产物保留 30 天供维护者下载。

正式共享盘部署流程如下（示例版本请替换，仅在改动已审查、提交且测试通过后执行）：

1. 确认 `git status --short` 为空，包括未跟踪文件，创建规范稳定 tag 并推送指定 tag 触发 CI：

   ```powershell
   git tag -a v1.2.3 -m "Build v1.2.3"
   # 可选：先在本地严格离线打包验证
   pwsh -File package.ps1 -Release -Tag v1.2.3
   # 将已经审查的提交推到远端后，推送指定 tag
   git push origin v1.2.3
   ```

2. 在 GitHub 仓库的 **Actions → CI → 对应 tag 的成功运行 → Artifacts** 下载 `windows-x86_64-v1.2.3`，解压后核对同目录包含 `OvOvOvertime-windows-x86_64.exe` 和 `update.json`。
3. 按上面的复制顺序放入共享盘根目录，或完整的 `v1.2.3` 一层子目录。客户端将更新目录指向该共享盘根目录，手动检查或等待启动自动检查，确认后安装。

CI 将 tag 经 `BUILD_TAG` 环境变量传给脚本并校验，使用 `-Online -Release -Tag $env:BUILD_TAG`，严格要求规范 exact tag 与干净工作区。分支和 PR 构建，以及选择分支的手动构建，使用 `-Online -Development`，即使该提交恰好有 tag 也生成开发版本。手动构建选择 tag 时仍走严格 tag 流程。开发 artifact 仅供维护者验证，**不要复制进正式共享盘更新根目录或其版本子目录**。开发 manifest 使用不带 `v` 的开发版本，目录更新器会报版本解析错误，可能影响正式更新检查。

只验证版本/manifest 脚本、不调用 Cargo：

```powershell
pwsh -File scripts/test-release.ps1
rustc --edition=2021 --test scripts/version.rs -o "$env:TEMP/ovov-version-tests.exe"
& "$env:TEMP/ovov-version-tests.exe"
```

工作流需提交到 GitHub 后由对应事件执行；本地脚本检查不代表远端 CI 已运行。

### 2.1 依赖说明

| 依赖 | 选择 | 原因 |
|---|---|---|
| `eframe` | 关闭默认 features，只开 `glow` + `default_fonts` | 默认后端 wgpu 体积大；glow 足够画表格 |
| `ureq` | 关闭默认 features（不带 TLS） | OA 是内网 `http://`，关掉 TLS 不依赖 rustls/ring（ring 需要 MSVC C 编译器，本机会报 D8050） |
| `image` | 只开 png | 解码窗口图标；本来就在 eframe 依赖图里 |
| `embed-resource`（build 依赖） | 3 | 嵌入 exe 图标/版本信息/清单；严格 release 失败时阻断 |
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
2. 开发者工具的「名称/值」表格（制表符 + 引号，空值也行；下例用 `<TAB>` 表示实际制表符）：

   ```text
   JSESSIONID<TAB>"16C5D8AA..."
   loginPageURL<TAB>""
   ts<TAB>"1792404832070"
   ```

3. 每行一个 `name: value` / `name=value`

`JSESSIONID` 是 HttpOnly，地址栏 `document.cookie` 看不到。会话过期时重新抓一次粘贴即可。

## 3. 配置

保存连接信息（服务器 / 登录方式 / 账号 / 密码密文 / Cookie）、上次查询区间和更新设置（自动检查、更新目录）；计算规则不写配置。旧配置没有更新字段时使用默认值。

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

规则引擎/配置/日期/模型/界面另有单元测试。离线验证：**108 个测试通过，3 个真实 OA 联调测试默认跳过**。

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
├─ package.ps1               # 按 Git 版本打包 exe + update.json
├─ allow-firewall.ps1        # 可选：加防火墙出站放行规则（需管理员）
├─ assets/                   # icon.png / icon.ico / app.rc / app.manifest / screenshot.png
├─ src/
│  ├─ main.rs                # 入口：字体 + 窗口图标 + eframe
│  ├─ app.rs                 # egui 界面：拉取 / 汇总 / 明细 / 导出
│  ├─ api.rs                 # 登录 / 取数 / 401 自愈 / Cookie 规范化
│  ├─ model.rs               # 接口 serde 模型 + 文本打卡解析
│  ├─ rules.rs               # 加班规则引擎（固定口径）
│  ├─ csv_export.rs          # CSV 导出（弹窗选路径）
│  ├─ config.rs              # 配置读写（连接 / 查询 / 更新设置）
│  ├─ version.rs             # 编译期 Git tag / 开发版本
│  ├─ updater.rs             # 本地 / 共享目录更新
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

程序行为（可审计）：访问配置里的 OA 地址，以及启用更新检查时配置的更新目录；安装更新需用户确认；不监听端口、无开机自启；密码只存 DPAPI 密文。

「未知发布者」的根因是没有代码签名证书。exe 已嵌入 `asInvoker` 清单，不会弹 UAC 提权；SmartScreen 只能靠签名/信誉解决。

## 7. 已知限制

- OA 请求只支持 `http://`（原因见 §2.1）；更新包通过本地目录或共享盘分发。
- 原生「另存为」对话框只在 Windows 实现；其它平台会直接导出到 `<exe 目录>/exports`。
- 只统计当前登录人（接口支持查他人，未做多人界面）。
- 依赖 OA 的字段语义（`is_holiday`、`sign_datetime`/文本打卡、`leaveDatas`）；OA 升级改字段时需要重新核对口径。