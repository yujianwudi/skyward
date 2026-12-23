# Skyward Recovery

**简体中文** · [English](README.en.md)　｜　[获取构建包](https://github.com/yujianwudi/skyward/actions/workflows/build.yml) · [支持的机型](#支持的机型) · [本地构建](#本地构建)

![Skyward Recovery](assets/hero.jpg)

本项目基于 Skyward 二次开发，为小米与 REDMI 国行设备提供第三方 Recovery。可以从手机、U 盘或电脑安装 ROM，备份和恢复数据，也能在 Android 无法启动时检查分区、导出日志。

本项目由社区利用业余时间维护，为爱发电。感谢 Kirk Lin（`kirklin/skyward`）开发原项目，感谢 `miyangyang/Skyward-madrid` 为小米 18 Pro Max 适配提供参考。这里不是小米官方发布渠道。

## 支持的机型

每次推送到 `main`，自动构建下面 **6 款机型的 10 份镜像**。正式版和 Beta 指小米原厂系统底包的渠道，不代表 Skyward 的发布等级或实机验证进度。

| 机型 | 正式版底包 | Beta 底包 | 目标分区 |
| --- | --- | --- | --- |
| 小米 18 Pro Max | OS4.0.36.0.XEOCNXM | OS4.0.100.2.XEOCNXM | `vendor_boot` |
| 小米 18 Pro | OS4.0.36.0.XFRCNXM | OS4.0.100.2.XFRCNXM | `vendor_boot` |
| 小米 18 | OS4.0.6.0.XEQCNXM | OS4.0.100.1.XEQCNXM | `vendor_boot` |
| REDMI K100 Pro Max | OS4.0.9.0.XGNCNXM | OS4.0.100.1.XGNCNXM | `recovery` |
| 小米 17 Ultra | OS4.0.9.0.XPACNXM | — | `recovery` |
| 小米 14 | OS4.0.2.0.XNCCNXM | — | `recovery` |

> [!IMPORTANT]
> **先核对手机型号、完整系统版本和分区**。小米 18 系列没有独立的 `recovery` 分区，使用与当前系统匹配的 `vendor_boot`。系统升级后应重新核对，不要沿用旧版镜像。其余三款使用 `recovery`。两类镜像不能互刷。

表内的「—」表示没有收录对应底包，不会改用其他渠道。其余 19 款[上游设备配置](devices/)仍可手动单选构建，不在日常自动构建和本分支六机型验证范围内。详见[设备适配记录](docs/xiaomi-devices.md)。

## 获取构建包

1. 登录 GitHub，打开本仓库的 [Actions → 构建 Skyward Recovery](https://github.com/yujianwudi/skyward/actions/workflows/build.yml)，选择 `main` 最近一次成功的运行。
2. 在页面底部 **Artifacts** 下载对应 ZIP。文件名按「机型、渠道、完整底包版本、目标分区、提交短号」排列。`stable` 是正式版，`beta` 是测试版；`tools` 是内部打包工具，不是刷机包。
3. 对照运行摘要里的 **ZIP SHA-256** 校验下载文件，再解压得到单个 `.img`。Windows 可以运行 `Get-FileHash .\文件名.zip -Algorithm SHA256`，Linux 可以运行 `sha256sum 文件名.zip`。

构建包保留 **7 天**。有仓库写入权限的维护者可点 **Run workflow**，按机型名称和渠道重建。「全部渠道」只包含有记录的组合；指定不存在的 Beta 会直接提示，不会混用正式版。普通推送和手动构建不创建 Release。

## 安装前请确认

- Bootloader 已解锁；已备份重要数据，并保留与当前系统匹配的原厂分区镜像和可用恢复途径。
- 下载的是 **Recovery 镜像压缩包**，不是 HyperOS 系统 OTA。不要直接把 ZIP 当作系统更新包安装。先确认设备实际分区布局、当前槽位和快照状态，不确定时不要刷入或切槽。
- 构建成功仅表示编译和自动检查通过，不保证所有底包在真机上的触控、解密、通信和启动都正常。反馈时请提供机型、完整系统版本、目标分区、构建编号和脱敏日志。
- 机内「Skyward 更新」仍使用上游发布源，不是本仓库的 Actions 下载入口。使用本分支镜像请以这里的版本表和构建产物为准。

## 功能概览

| 入口 | 用途 |
| --- | --- |
| 安装 | 从内部存储、U 盘或 ADB 侧载安装兼容的完整 A/B 包、脚本 ZIP 和分区镜像 |
| 备份与恢复 | 备份和恢复系统、应用及个人文件；可用范围取决于设备和解密状态 |
| 文件与连接 | 文件管理、终端、USB 文件传输与日志导出 |
| 双系统 | 安装兼容的第二系统，查看两套系统的启动与分区关系 |

<p align="center">
  <img src="assets/home.png" width="30%" alt="首页">
  <img src="assets/settings-dark.png" width="30%" alt="深色模式下的设置">
  <img src="assets/time-zone.png" width="30%" alt="时区">
</p>

<details>
<summary>展开功能截图与使用说明</summary>

## 功能

### 双系统

![一台手机可以安装两个系统](slides/zh-CN/out/01-dual-boot.png)

![切换系统只改写两个分区](slides/zh-CN/out/02-dual-boot-partitions.png)

第二系统的安装包格式和启动过程见下文的[双系统的工作方式](#双系统的工作方式)。

### 解密

![用锁屏图案或密码解密 data 分区](slides/zh-CN/out/03-decrypt.png)

### 安装

![从三个来源安装四种安装包](slides/zh-CN/out/04-install.png)

刷机包的安装脚本可以使用 `7za` 和 `zstd`，支持刷入 super 镜像使用 zstd 压缩的第三方 ROM；`unzip -p` 边解压边输出镜像。安装脚本还可以使用 `avbctl` 关闭验证启动的校验，使用 `resetprop` 读取和设置属性。

分区镜像按内容识别：boot、init_boot、vendor_boot、recovery、dtbo、vbmeta 和整个 super 的镜像各自刷入对应的分区；包含 erofs、ext4 或 f2fs 文件系统的镜像可以刷入当前槽位在 super 中的任何一个逻辑分区，刷入前这个逻辑分区会调整为镜像的大小，和 fastbootd 的做法相同。内容无法识别的镜像按文件名刷入同名的分区，例如 `modem.img` 刷入 modem，这个分区必须在两个槽位各有一份，或者是 super 中的逻辑分区。文件名取第一个点之前的部分，并去掉槽位后缀，所以 `system_a.sparse.img` 对应 system。adb sideload 发送的镜像没有文件名：内容无法确定分区的时候，选择分区的页面会列出所有可以刷入的分区，由你选择之后再刷入。选择分区的页面显示每个分区的容量，容纳不下镜像的分区不能选择。sparse 格式的镜像在刷入时展开。系统更新尚未合并的时候，暂不刷入 super 和其中的逻辑分区。

### 在线更新

![系统和 Skyward 都能在线更新](slides/zh-CN/out/05-updates.png)

### 备份和恢复

![系统、应用、照片和 IMEI 都可以备份](slides/zh-CN/out/06-backup.png)

### 文件管理

![在 Skyward 中管理手机里的文件](slides/zh-CN/out/07-files.png)

### 终端

![手机上就能运行 root shell](slides/zh-CN/out/08-terminal.png)

### 连接电脑

![用数据线连接电脑，传文件和刷写分区](slides/zh-CN/out/09-computer.png)

### 清除数据

![每一项都写明会清除哪些内容](slides/zh-CN/out/10-wipe.png)

### 替换原厂 recovery

![系统发来的请求，Skyward 照常处理](slides/zh-CN/out/11-requests.png)

### 搜索

![输入拼音首字母，就能找到功能](slides/zh-CN/out/12-search.png)

### 高级

![系统出了问题，可以先在这里修复](slides/zh-CN/out/13-tools.png)

### 关于本机

![电池剩余容量和充电循环都能查看](slides/zh-CN/out/14-specs.png)

### 其他功能

- 重启到系统、recovery、fastboot、bootloader 和 EDL，切换启动槽位
- 浅色和深色模式
- 15 种语言：简体中文、繁體中文、English、Türkçe、Русский、Українська、Español、Português (Brasil)、Bahasa Indonesia、Tiếng Việt、Deutsch、Français、Italiano、Polski 和日本語。系统语言在这些语言之中时，Skyward 启动后使用系统语言，其他情况使用英文

### 没有系统时

![super 中没有系统，也能装回一个系统](slides/zh-CN/out/15-no-system.png)

</details>

<details>
<summary>展开双系统原理与安装包格式</summary>

## 双系统的工作方式

Skyward 可以在手机自身分区中的系统旁边安装第二系统，主系统是 HyperOS 或者第三方 ROM 都可以，并在首页的“双系统”中切换。第二系统的根文件系统是 data 分区中的一个文件，文件系统不能移动或删除它，Skyward 直接通过分区读写其中的内容；两个系统的启动镜像保存在另一个这样的文件中。切换系统只改写下次启动槽位的 boot 和 init_boot 分区，每一步都先记录在 /metadata 中，切换过程中断电的话，Skyward 下次启动时会完成这次切换。vendor_boot、dtbo、recovery、vbmeta、固件和 super 都保持不变，第二系统使用主系统的 vendor_boot 和 dtbo 启动。

其他操作写入启动分区之前，Skyward 会先把主系统的启动镜像写回：安装、切换启动槽位、fastboot、恢复出厂设置，以及备份或恢复启动分区。系统更新尚未合并的时候，暂不切换到第二系统；备份 data 分区的时候不包含第二系统。

第二系统的安装包是 zip 文件，和其他安装包一样在“安装”页面安装：

| 文件 | 内容 |
| --- | --- |
| `system.toml` | `id`、`name`、`version` 和 `filesystem`；`init` 是根文件系统中第一个运行的程序，默认为 `/sbin/init`；`minimum` 是根文件系统至少需要的空间，单位为字节 |
| `boot.img` | bootloader 启动的内核 |
| `rootfs.img` | 根文件系统的镜像，格式为 `filesystem` 指定的文件系统 |
| `init_boot.img` | 只有自带第一阶段 ramdisk 的系统需要 |

没有自带 init_boot 镜像的系统，从 Skyward 生成的 init_boot 镜像启动。其中的程序按照主系统第一阶段的方式加载第一阶段的内核模块，包括模块之间的软依赖和内核命令行中给模块的参数，然后在 data 分区中找到根文件系统，挂载之后运行其中的 `init`。启动过程中出现任何错误，这个程序都会进入 Skyward，和主系统启动失败时进入 recovery 一样：它在 misc 中留下原因，把当前槽位 recovery 分区中的 ramdisk 按照 bootloader 启动 recovery 时内核解包的方式解包到自己的 ramdisk 上，然后交给 Skyward 的第一个程序运行，所以无论 bootloader 怎样处理重启，都能进入 Skyward。Skyward 显示原因；用户在“双系统”中切换之前，下次启动的仍是第二系统。启动长时间没有进展时，这个程序改为重启到 recovery；交给第二系统之前手机重启的话，下次启动时它会在 misc 中看到同样的请求，先进入 Skyward。两种方式都无法进入 Skyward 时，手机停留在出错的地方，不会反复启动同一个系统。自带第一阶段 ramdisk 的系统可以运行 Skyward 放在 `/skyward/map` 的程序，它把根文件系统映射为块设备，并输出设备节点的路径。每次切换到第二系统，Skyward 都用自己带的程序写入第二系统的 init_boot 镜像，所以更新 Skyward 以后，第二系统也用新的程序启动。

正在运行的系统也可以请求切换：在 misc 中写入 `boot-recovery` 和 `--switch_system=installed`，或者 `--switch_system=` 加上第二系统的 `id`，然后重启到 recovery。bootloader 仍然启动这个槽位的话（小米 13 Ultra 连着 USB 线时可能这样），Skyward 的程序会在下次启动时在 misc 中看到这个请求，先进入 Skyward。

</details>

## 本地构建

请使用 Linux 或 WSL，准备 Python 3.11+、[仓库指定的 Rust 工具链](rust-toolchain.toml)、Android NDK r29、cargo-ndk 4.1.2 和 lz4 命令。小米 18 系列还需 Python lz4 模块。以下以小米 14 正式版为例，从仓库根目录执行，输出路径应为空。

```sh
cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward
cargo build --locked --release -p skyward-pack
RUSTFLAGS="-C target-feature=+crt-static" cargo ndk -t arm64-v8a --platform 30 \
  build --locked --release -p skyward-system-init --target-dir target/system-init
mkdir -p tools
cp target/aarch64-linux-android/release/skyward target/release/skyward-pack tools/
cp target/system-init/aarch64-linux-android/release/system-init tools/

python3 scripts/ci_matrix.py
python3 scripts/device_image.py info --device houji --track stable
python3 scripts/device_image.py fetch --device houji --track stable --stock stock/houji.img
python3 scripts/device_image.py pack --device houji --track stable --stock stock/houji.img --out out/houji/recovery.img
```

每一步的机型、渠道和底包版本必须一致。版本以[正式版清单](ci/devices.toml)和 [Beta 清单](ci/beta.toml)为准，历史底包需显式指定。完整流程见[构建工作流](.github/workflows/build.yml)。

<details>
<summary>展开测试、界面预览与翻译说明</summary>

测试和代码检查在电脑上运行；只在手机上运行的代码按照手机目标检查：

```sh
python3 -m unittest discover -s scripts -p 'test_*.py'
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo ndk -t arm64-v8a --platform 30 clippy --locked --workspace --all-targets -- -D warnings
```

名称以 `on_the_phone` 开头的测试会创建文件系统、挂载分区、设置加密密钥，这些操作只有手机能够完成。把一台已经进入 Skyward、数据分区已经打开的手机通过 adb 连接到电脑，`cargo ndk` 会把每个测试程序推送到手机上运行，测试逐个执行：

```sh
cargo ndk -t arm64-v8a --platform 30 test -p skyward -p skyward-block -p skyward-files -p skyward-install -p skyward-mtp -p skyward-vab on_the_phone -- --test-threads=1
```

`skyward-preview` 无需手机，在电脑上把页面绘制成 PNG 文件：每个页面完整绘制成长截图的样子，覆盖它可能处于的各种状态，另外还有触摸和动画过程中某些时刻的屏幕。`--lang` 按照地区代码选择语言，例如 `en` 或者 `zh-TW`：

```sh
cargo run --release -p skyward-preview -- target/preview --lang en
```

### 翻译

每种语言的文字是 `crates/skyward-ui/locales` 里的一个文件，以地区代码命名，例如 `tr.toml`、`pt-BR.toml`。`en.toml` 是参照文件，每条文字上方的注释说明它显示在哪里。构建时会读取全部文件，缺少某条文字，或者花括号里的名称和英文不一致，构建就会停止。

修正翻译时，直接修改对应语言文件里的文字。用 `skyward-preview --lang` 把页面按这种语言绘制出来检查效果：每绘制完一个页面，它会列出这个页面上显示不下的文字：`cut short in` 是以省略号结尾的文字，`set at 80% in` 是为了放进按键、按钮或滑动条而缩小了字号的文字，`past the edge in` 是超出屏幕的文字，`overlap in` 是互相重叠的两段文字。

</details>

## 许可证

[AGPL-3.0-or-later](LICENSE)
