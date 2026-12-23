# Skyward Recovery $tag

适用于 **$phones 款国行机型** · $stable 份正式版底包 + $beta 份 Beta 底包 · [对应源码]($source)

> **先看完整系统版本，再点表里的版本号下载**。这里的正式版和 Beta 指小米原厂底包渠道，不代表 Skyward 已通过全部实机验证。没有完全匹配的版本，请不要用相近版本替代。

## 本版变化

$changes

## 选择镜像

$table

小米 18 系列没有独立的 `recovery` 分区。升级系统后需要重新核对 `vendor_boot` 版本。其余机型请以表格中的目标分区为准，不要互刷。

## 安装前核对

1. 下载对应的 ZIP 和 [SHA256SUMS]($checksums)，校验 **ZIP 文件**。Windows：`Get-FileHash .\文件名.zip -Algorithm SHA256`；Linux：`sha256sum 文件名.zip`。
2. 解压后应只有一个 `.img`。这不是 HyperOS 升级包，不要把压缩包当成 ROM 直接安装。
3. 确认 Bootloader 已解锁、目标分区和槽位正确，备份重要数据，并保留同版本的原厂镜像及恢复途径。系统更新正在合并，或状态不明时，先不要写入相关分区。

## 已知限制与反馈

- 自动打包和完整性校验不等同于实机测试。触控、解密、联网和系统更新需要按机型、底包分别验证。
- 机内「Skyward 更新」仍读取上游发行源。本项目镜像请以本页为准。
- 反馈请注明手机型号、完整系统版本、所选渠道、版本标签、复现步骤及脱敏日志。请勿提供锁屏密码或个人文件。

## 致谢

感谢 Kirk Lin（`kirklin/skyward`）开发原项目，感谢 `miyangyang/Skyward-madrid` 的小米 18 Pro Max 适配工作，也感谢参与测试与反馈的用户。本项目由社区为爱发电，非小米官方产品。

[设备适配说明]($devices) · [许可协议]($license) · 构建提交：`$short`
