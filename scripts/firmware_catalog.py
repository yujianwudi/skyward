"""Immutable firmware pins: one head per phone/track, plus exact archived versions."""
import json
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = "ci/devices.toml"
BETA_MANIFEST = "ci/beta.toml"
MANIFESTS = {"stable": MANIFEST, "beta": BETA_MANIFEST}
LABELS = {"stable": "正式版", "beta": "Beta"}
ALL_TRACKS = "全部渠道"
# Reviewed Android 17 build families, not a general Xiaomi versioning rule.
# Stop on a new family (and review these pins) rather than guessing by OS number.
FAMILIES = {"stable": "17OS4.0.", "beta": "17OS4.1."}
VENDOR_BUILDS = {"madrid": "XEOCNXM", "hongkong": "XFRCNXM", "venice": "XEQCNXM"}
SUFFIXES = {**VENDOR_BUILDS, "songyuan": "XGNCNXM", "nezha": "XPACNXM", "houji": "XNCCNXM"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def load(path):
    return tomllib.loads(path.read_text(encoding="utf-8"))


def encode(row):
    return "".join(f"{k} = {json.dumps(v, ensure_ascii=False)}\n" for k, v in row.items())


def image_config(text, row):
    """Attach the exact packaging pin without making vendor_boot a [stock] recovery."""
    config = tomllib.loads(text)
    require("image_base" not in config, "设备配置已含打包身份")
    require(config["device"]["model"] == row["name"].replace("小米", "Xiaomi"), "打包机型不符")
    if row["partition"] == "recovery":
        require(config["stock"]["version"] == row["version"] and config["stock"]["recovery"] == row["sha256"],
                "独立 recovery 的原厂配置与打包底包不符")
    else:
        require("stock" not in config and row["partition"] == "vendor_boot", "vendor_boot 不能启用独立 recovery")
    fields = {k: row[k] for k in ("version", "track", "partition", "sha256")}
    return text.rstrip() + "\n\n[image_base]\n" + encode(fields)


def track_id(label):
    for track, name in LABELS.items():
        if name == label:
            return track
    raise ValueError("请明确选择正式版或 Beta")


def number(version):
    return tuple(map(int, version.removeprefix("OS").rsplit(".", 1)[0].split(".")))


def matches_family(track, incremental):
    return (isinstance(incremental, str) and incremental.startswith(FAMILIES[track])
            and re.fullmatch(r"17OS\d+\.\d+\.\d{6}\.\d{9}\.[A-Z0-9]+\.[A-Z]", incremental) is not None)


def check_version(key, version):
    require(key in SUFFIXES and re.fullmatch(r"OS[0-9]{1,3}(?:\.[0-9]{1,6}){3}\." + SUFFIXES[key], version),
            "必须使用与手机匹配的完整国行版本号（含末尾字母）")


def validate_pin(key, track, row, identity):
    name, version = identity["name"], row["version"]
    check_version(key, version)
    require(track in MANIFESTS and row["track"] == track and matches_family(track, row["incremental"]),
            f"{name} 系统渠道与已核对的 OTA 内部构建分支不符")
    fields = {"name", "partition", "mib", "track", "version", "incremental", "package", "sha256"}
    if key in VENDOR_BUILDS:
        fields.update({"metadata_size", "payload_size", "payload_offset", "ota_size", "metadata_sha256"})
    require(set(row) == fields and type(row["mib"]) is int
            and all(row[k] == identity[k] for k in ("name", "partition", "mib")),
            f"{name} 机型、分区或固件字段不一致")
    require(re.fullmatch(r"[a-f0-9]{64}", row["sha256"]), f"{name} 原厂分区哈希错误")
    prefix = f"https://cdnorg.d.miui.com/{version}/{key}-ota_full-{version}-user-17.0-"
    require(row["package"].startswith(prefix) and re.fullmatch(r"[0-9a-f]{10}\.zip", row["package"][len(prefix):]),
            f"{name} 必须使用匹配的无签名参数公开完整包")
    if key in VENDOR_BUILDS:
        require(row["partition"] == "vendor_boot" and row["mib"] == 128, f"{name} 分区错误")
        require(re.fullmatch(r"[a-f0-9]{64}", row["metadata_sha256"]), "OTA 清单哈希错误")
        for field in ("metadata_size", "payload_size", "payload_offset", "ota_size"):
            require(type(row[field]) is int and 0 < row[field] < 64 << 30, "OTA 布局无效")
        require(24 < row["metadata_size"] <= 2 << 20 and row["metadata_size"] < row["payload_size"]
                and row["payload_offset"] + row["payload_size"] <= row["ota_size"], f"{name} OTA 布局错误")
    else:
        require(row["partition"] == "recovery" and row["mib"] == 100, f"{name} 分区错误")


def archive_path(key, track, version):
    check_version(key, version)
    require(track in MANIFESTS, "无效系统渠道")
    return f"ci/history/{key}/{track}/{version}.toml"


def resolve(root, key, track, version="", *, heads=None):
    """Resolve only an exact, checked-in pin. Never silently fall back to another track."""
    require(track in MANIFESTS and key in SUFFIXES, "未知的机型或渠道")
    current = (heads if heads is not None else load(root / MANIFESTS[track])).get(key)
    require(current, f"未配置{LABELS[track]}底包，请先更新该渠道")
    if not version or current["version"] == version:
        return current
    path = root / archive_path(key, track, version)
    require(path.is_file(), f"未收录该机型的{LABELS[track]}历史版本：{version}")
    row = load(path)
    validate_pin(key, track, row, current)
    require(row["version"] == version and number(version) < number(current["version"]), "历史版本记录不符")
    return row
