# Skyward Recovery

[简体中文](README.md) · **English**　|　[Releases](https://github.com/yujianwudi/skyward/releases) · [CI builds](https://github.com/yujianwudi/skyward/actions/workflows/build.yml) · [Supported devices](#supported-devices) · [Build locally](#build-locally)

[![Build status](https://github.com/yujianwudi/skyward/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/yujianwudi/skyward/actions/workflows/build.yml)

A community recovery for Xiaomi and REDMI devices running Chinese firmware. Even when Android will not boot, you can install a compatible ROM from USB or a computer, inspect partitions and export logs. Access to encrypted internal storage depends on the device and OS version.

> **First download?** Match the model and complete OS version below. Start with [published releases](https://github.com/yujianwudi/skyward/releases). If there is no match, check [temporary Actions builds](https://github.com/yujianwudi/skyward/actions/workflows/build.yml). Do not substitute an image for a similar build.

## Supported devices

`main` builds and release drafts share one inventory: **10 images for six models**. Stable and Beta describe stock firmware, not Skyward's release status or hardware validation.

| Model | Stable firmware | Beta firmware | Target |
| --- | --- | --- | --- |
| Xiaomi 18 Pro Max | OS4.0.36.0.XEOCNXM | OS4.0.100.2.XEOCNXM | `vendor_boot` |
| Xiaomi 18 Pro | OS4.0.36.0.XFRCNXM | OS4.0.100.2.XFRCNXM | `vendor_boot` |
| Xiaomi 18 | OS4.0.6.0.XEQCNXM | OS4.0.100.1.XEQCNXM | `vendor_boot` |
| REDMI K100 Pro Max | OS4.0.9.0.XGNCNXM | OS4.0.100.1.XGNCNXM | `recovery` |
| Xiaomi 17 Ultra | OS4.0.9.0.XPACNXM | — | `recovery` |
| Xiaomi 14 | OS4.0.2.0.XNCCNXM | — | `recovery` |

> [!IMPORTANT]
> **Match the phone, full firmware version and partition**. The Xiaomi 18 series has no separate `recovery` partition. It needs a matching `vendor_boot` image. Check again after every OS update. The other three models use `recovery`. Never interchange these images.

A dash means that no build is pinned for that channel. There is no silent fallback. The 19 other [upstream profiles](devices/) can still be built individually, outside the six-model build and validation scope. See the [device notes in Chinese](docs/xiaomi-devices.md).

## Get a build

| Source | Best for | How to choose |
| --- | --- | --- |
| [Releases](https://github.com/yujianwudi/skyward/releases) | Regular use | Click your exact version in the release table. Download `SHA256SUMS` from the same release. |
| [Actions](https://github.com/yujianwudi/skyward/actions/workflows/build.yml) | Testing new commits | Sign in, open a successful `main` run and find the download table under “下载清单与校验值”. Artifacts expire in 7 days. |

**Example:** For a REDMI K100 Pro Max on `OS4.0.100.1.XGNCNXM`, choose the Beta `recovery` image, not the stable `OS4.0.9.0.XGNCNXM` image. The `tools` artifact is not a firmware package.

Verify the **ZIP** against `SHA256SUMS` from that run or release. Use `Get-FileHash .\filename.zip -Algorithm SHA256` in PowerShell or `sha256sum filename.zip` on Linux. Extract the single `.img` only after the hash matches.

<details>
<summary>Maintainers: manual builds and release drafts</summary>

Use **Run workflow** to select a model and stock channel. The default includes all available combinations. Unavailable Beta selections never fall back to stable. Neither a push to `main` nor a manual run creates a release. Only a matching version tag creates a draft for human review. See the [release guide in Chinese](docs/releasing.md).

</details>

## Before installing

- You need an unlocked bootloader, backups of important data, the correct stock image and a working way to restore it.
- This is a **recovery image archive**, not a HyperOS OTA. Do not sideload the ZIP as a system update. Verify the device layout, current slot and snapshot state before writing. If unsure, do not flash or switch slots.
- A passing build is not a hardware test. When reporting issues, include the model, full firmware version, partition, build number and redacted logs.
- The in-device Skyward updater still reads upstream releases. Use this fork’s Releases or Actions builds instead.

## Features at a glance

![Skyward Recovery](assets/hero.jpg)

| Page | What it does |
| --- | --- |
| Install | Install compatible full A/B packages, scripted ZIPs or partition images from local storage, USB or ADB sideload |
| Backup and restore | Back up and restore a system, apps and personal files, subject to device and decryption support |
| Files and connectivity | Browse files, use the terminal, transfer files over USB and export logs |
| Dual boot | Install a compatible second system and inspect how it shares the phone's partitions |

<p align="center">
  <img src="assets/home.png" width="30%" alt="Home">
  <img src="assets/settings-dark.png" width="30%" alt="Settings in dark mode">
  <img src="assets/time-zone.png" width="30%" alt="Time zone">
</p>

<details>
<summary>Feature gallery and usage notes</summary>

## Features

### Dual boot

![One phone holds two systems](slides/en/out/01-dual-boot.png)

![A switch rewrites only two partitions](slides/en/out/02-dual-boot-partitions.png)

How a second system is packaged and started is in
[How dual boot works](#how-dual-boot-works).

### Decryption

![Decrypt data with the screen lock](slides/en/out/03-decrypt.png)

### Installing

![Four kinds of packages from three places](slides/en/out/04-install.png)

Install scripts get `7za` and `zstd`, which ROMs with a super image compressed by
zstd use to flash it, and an `unzip` whose `-p` streams the image as it reads it.
They also get `avbctl` and `resetprop`, to turn off verified boot's checks and to
read and set properties.

A partition image is told by what it holds. Images of boot, init_boot,
vendor_boot, recovery, dtbo, vbmeta and of a whole super each go to their own
partition. One that holds an erofs, ext4 or f2fs filesystem goes to any logical
partition the running slot has in super, which is first made as large as the
image, as fastbootd makes it. An image that tells nothing of itself goes to the
partition its file is named after, as `modem.img` goes to modem, where the phone
has that partition in both slots or as a logical one in super. The name is read
up to its first dot and without a slot's suffix, so `system_a.sparse.img` is
named after system. An image adb sideload sends has no file name: where what it
holds does not tell its partition, the page lists every partition it can go to,
and it goes to the one you choose. The page shows the room each partition has
for the image, and a partition the image does not fit in can't be chosen. An
image in the sparse format is expanded as it is written. While a system update
waits to be merged, super and the logical partitions in it are not flashed.

### Online updates

![Update the system and Skyward online](slides/en/out/05-updates.png)

### Backup and restore

![Back up the system, apps, photos and IMEI](slides/en/out/06-backup.png)

### File manager

![Manage the phone's files in Skyward](slides/en/out/07-files.png)

### Terminal

![Run a root shell right on the phone](slides/en/out/08-terminal.png)

### Connecting a computer

![Move files and flash partitions over USB](slides/en/out/09-computer.png)

### Wiping data

![Every choice says what it wipes](slides/en/out/10-wipe.png)

### Replacing the stock recovery

![Skyward does what the system asks](slides/en/out/11-requests.png)

### Search

![Type a few letters to find a feature](slides/en/out/12-search.png)

### Advanced

![When something breaks, fix it here first](slides/en/out/13-tools.png)

### About phone

![Check battery health and charge cycles](slides/en/out/14-specs.png)

### Other features

- Reboot to system, recovery, fastboot, bootloader or EDL, and switch slots
- Light and dark themes
- 15 languages: 简体中文, 繁體中文, English, Türkçe, Русский, Українська, Español,
  Português (Brasil), Bahasa Indonesia, Tiếng Việt, Deutsch, Français, Italiano,
  Polski and 日本語. Skyward starts in the system's language where it speaks it,
  and in English otherwise

### Without a system

![Skyward starts even without a system](slides/en/out/15-no-system.png)

</details>

<details>
<summary>Dual-boot layout and package format</summary>

## How dual boot works

Skyward installs a second system beside the one in the phone's own partitions,
whether that is HyperOS or a custom ROM, and switches between them from **Dual boot**
on its home page. The second system's root is a file in the data partition that the
filesystem may neither move nor delete, read and written through the partition
itself; the boot images of both systems are kept in another such file. A switch
writes only the boot and init_boot partitions of the slot that starts next, and
keeps each step on /metadata first, so a switch cut off by a loss of power is
finished when Skyward next starts. vendor_boot, dtbo, recovery, vbmeta, the firmware
and super stay as they are, and the second system starts with the installed
system's vendor_boot and dtbo.

Before anything else writes the boot partitions, Skyward puts the installed system's
boot images back: an install, a slot switch, fastboot, a factory reset, and a backup
or restore of the boot partitions. The second system waits while a system update is
still to be merged, and backups of the data partition leave it out.

A second system installs from a zip on the Install page, as any other package does:

| File | What it holds |
| --- | --- |
| `system.toml` | `id`, `name`, `version` and `filesystem`; `init`, the program the root starts with, `/sbin/init` unless given; `minimum`, the least room the root takes, in bytes |
| `boot.img` | The kernel the bootloader starts |
| `rootfs.img` | The root filesystem's image, of the `filesystem` named |
| `init_boot.img` | Only for a system with a first ramdisk of its own |

A system without an init_boot image of its own starts from one Skyward makes. Its
program loads the installed system's first-stage kernel modules the way that
system's first stage loads them, with their soft dependencies and the settings the
kernel command line gives them, finds the root in the data partition, mounts it and
starts `init` there. If anything stops it, it brings Skyward up, as a failed start
of the installed system ends in the recovery: it leaves the reason in misc, unpacks
the ramdisk of the slot's recovery partition over its own, as the kernel unpacks it
when the bootloader starts the recovery, and hands over to Skyward's first program,
so Skyward comes up however the bootloader treats a restart. Skyward shows why, and
the second system still starts next until the user switches on Dual boot. A start
that stops moving restarts into the recovery instead, and a phone restarted before
the hand-over finds the same request in misc at its next start, which brings
Skyward up before anything else. Where Skyward comes up neither way, the phone stays
where it stopped, and never starts the same again and again. A system with a first
ramdisk of its own finds Skyward's program at `/skyward/map`, which lays the root
out as a block device and prints its node. Each switch to the second system writes
its init_boot image with the program of the Skyward that switches, so an updated
Skyward starts it with the new program.

A running system switches by writing `boot-recovery` with
`--switch_system=installed`, or `--switch_system=` and the second system's `id`, to
misc, and restarting into recovery. Where the bootloader starts the slot again, as
the 13 Ultra's can with a USB cable in, Skyward's program finds the request in misc
at the next start and brings Skyward up before anything else.

</details>

## Build locally

Use Linux or WSL with Python 3.11+, the pinned [Rust toolchain](rust-toolchain.toml), Android NDK r29, cargo-ndk 4.1.2 and the lz4 CLI. Xiaomi 18 series images also need the Python lz4 module. This example uses the Xiaomi 14 stable pin. Run it from the repository root with unused output paths.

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

Use the same device, track and firmware for all steps. The [stable](ci/devices.toml) and [Beta](ci/beta.toml) manifests are the source of truth. See the [workflow](.github/workflows/build.yml) for the CI recipe.

<details>
<summary>Testing, previews and translations</summary>

Tests and lints run on the computer; what runs only on the phone is linted for it:

```sh
python3 -m unittest discover -s scripts -p 'test_*.py'
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo ndk -t arm64-v8a --platform 30 clippy --locked --workspace --all-targets -- -D warnings
```

The tests whose names start with `on_the_phone` make filesystems, mount them and
set encryption keys, which only a phone does. With a phone in Skyward attached over
adb, its data partition open, `cargo ndk` pushes each test program to the phone and
runs it there, one test at a time:

```sh
cargo ndk -t arm64-v8a --platform 30 test -p skyward -p skyward-block -p skyward-files -p skyward-install -p skyward-mtp -p skyward-vab on_the_phone -- --test-threads=1
```

`skyward-preview` draws the pages on the computer, as PNG files, without a phone:
each page whole, as a long screenshot shows it, in the states it can be in, and the
screen at moments of touches and motion. `--lang` picks the language by a locale
such as `en` or `zh-TW`:

```sh
cargo run --release -p skyward-preview -- target/preview --lang en
```

### Translations

Each language's texts are one file in `crates/skyward-ui/locales`, named by its
locale: `tr.toml`, `pt-BR.toml`. `en.toml` is the reference, with a comment on
where each text shows. The build reads every file and stops on a text that is
missing, or that names a value in braces the English text does not.

To correct a translation, change its text in the language's file. To check how it
looks, draw the pages in that language with `skyward-preview --lang`. With each
page, it says which texts did not fit their place: `cut short in` for a text that
ends in an ellipsis, `set at 80% in` for a label set smaller to fit its key, button
or slider, `past the edge in` for a text that runs off the screen, and `overlap in`
for two texts that run into each other.

</details>

## Credits

This volunteer fork builds on Kirk Lin’s Rust recovery (`kirklin/skyward`) and the Xiaomi 18 Pro Max work in `miyangyang/Skyward-madrid`. Thank you to both projects and everyone who tests builds and reports issues. This is not an official Xiaomi distribution.

## License

[AGPL-3.0-or-later](LICENSE)
