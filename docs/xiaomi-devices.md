# 六款国行机型的构建与验证

基于 Kirk Lin 的 Skyward 官方代码，沿用 miyangyang / Skyward-madrid 的小米 18 Pro Max 适配经验及旧分支的六机型验证资料。仅接入设备支持与打包工具。不包含旧分支的首页、Root 管理、更新中心、手动刷写改版和自动发行流程。

| 机型 | 正式版系统底包 | Beta 系统底包 | 镜像 |
| --- | --- | --- | --- |
| 小米 18 Pro Max | OS4.0.36.0.XEOCNXM | OS4.0.100.2.XEOCNXM | vendor_boot · 128 MiB |
| 小米 18 Pro | OS4.0.36.0.XFRCNXM | OS4.0.100.2.XFRCNXM | vendor_boot · 128 MiB |
| 小米 18 | OS4.0.6.0.XEQCNXM | OS4.0.100.1.XEQCNXM | vendor_boot · 128 MiB |
| REDMI K100 Pro Max | OS4.0.9.0.XGNCNXM | OS4.0.100.1.XGNCNXM | recovery · 100 MiB |
| 小米 17 Ultra | OS4.0.9.0.XPACNXM | — | recovery · 100 MiB |
| 小米 14 | OS4.0.2.0.XNCCNXM | — | recovery · 100 MiB |

另保留小米 18 Pro Max 的历史 Beta OS4.0.100.1.XEOCNXM。正式版、Beta 指原厂系统渠道，不代表本项目已完成实机验证。小米 18 系列没有独立 recovery；系统升级后需重新核对完整版本，不能沿用旧版 vendor_boot。

## 设备范围

- 小米 18 Pro Max 和 18 Pro：按名称选择主触控设备、优先匹配主屏分辨率；小米 18 标准版使用自己的触控、ST54 和 NFC 驱动配置。三款均保留原厂非 Recovery 片段，首次无配置时默认不开 ADB。
- REDMI K100 Pro Max：先加载 ST54L 所需驱动并准备设备节点，再启动依赖它的服务。
- 小米 14：在 Weaver 前提供唤醒锁服务；仅该配置启用 VNDK 只读内存副本，避免占用 system_ext。旧设备的 OTA 曾有未结束记录，必须重新确认状态；本次未验证实际更新。
- 小米 17 Ultra：以对应国行版本的原厂 recovery 为基础。三款独立 recovery 机型按设备配置复位无线驱动，保留原厂属性及原有压缩格式。
- 运行内核的模块索引、跨目录依赖处理、输入设备重扫属于公共硬件层。未指定主触控设备的机型仍按默认方式选择；没有 WLAN 退出配置的机型不执行驱动卸载。

## 构建

推送到 `main` 后，**构建 Skyward Recovery** 自动读取两份当前底包清单，生成 6 款机型的 10 份镜像：6 份正式版、4 份 Beta。历史版本不参与自动构建。手动运行时可以按机型名称和渠道筛选，也可以单独选择其余上游机型。明确选择没有记录的 Beta 时会停止，不会替换为正式版。

成功运行的「下载清单与校验值」按机型和渠道汇总下载入口，并提供 ZIP 的 `SHA256SUMS`。普通推送和手动运行只生成 7 天有效的临时产物。与工作区版本一致的 `v*` 标签同样构建这 10 份镜像，逐包复验后只生成发行草稿，由维护者决定何时公开。历史版本与其余上游机型不进入草稿。工作流不自动跟踪小米新底包。详见[下载说明](../README.md#获取构建包)、[发行维护指南](releasing.md)和[工作流定义](../.github/workflows/build.yml)。

在 Linux 或 WSL 中使用 Python 3.11+、lz4 命令；打包 18 系列另需 Python lz4。将按官方工作流编译的 skyward、system-init 和 skyward-pack 放在 tools/。从仓库根目录执行，示例为小米 14：

```bash
python3 scripts/device_image.py info --device houji
# 已有匹配的原厂镜像时跳过 fetch，并给 pack 指定 --stock 路径。
python3 scripts/device_image.py fetch --device houji --stock stock/houji.img
python3 scripts/device_image.py pack --device houji --stock stock/houji.img --out out/houji/recovery.img
```

设备参数由 devices 下的配置文件名决定。Beta 和历史版本须给每一步传递相同的 --track 和 --firmware。示例为小米 18 Pro Max：

```bash
python3 scripts/device_image.py info --device madrid --track beta --firmware OS4.0.100.2.XEOCNXM
python3 scripts/device_image.py pack --device madrid --track beta --firmware OS4.0.100.2.XEOCNXM --stock stock/madrid-beta.img --out out/madrid-beta/vendor_boot.img
```

当前记录在 ci/devices.toml、ci/beta.toml；归档记录在 ci/history/。选定版本必须符合原厂分区摘要。Beta 构建使用独立的临时配置，不覆盖仓库默认配置。离线完整性校验不是厂商签名，也不能证明设备一定能启动。

## 验证

- 运行 `cargo test --locked --workspace` 和 `python3 -m unittest discover -s scripts -p 'test_*.py'`；使用官方工作流的主机与 Android Clippy 检查。
- 离线检查原厂摘要、设备和版本、分区长度、嵌入的程序与配置、原厂属性、本地镜像摘要。vendor_boot 还核对其它片段、设备树和启动参数。
- 实机需按版本逐台复测：启动、主屏触控、按键、息屏唤醒、数据解锁、无线网络、重启和原厂回退。系统更新未结束或槽位状态不明确时，先停止实机刷写。
