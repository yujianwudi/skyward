"""Select current firmware pins for Actions without creating missing channels."""

import argparse
import json
import os
from pathlib import Path
import re

import device_image
import firmware_catalog as catalog
from firmware_catalog import ROOT, require

ALL_PHONES = "全部适配机型"


def version_tag():
    return "v" + catalog.load(ROOT / "Cargo.toml")["workspace"]["package"]["version"]


def stem(job, revision):
    """The tag matcher accepts only stable assets. Never give Beta the same prefix."""
    if revision.startswith("v"):
        require(revision == version_tag(), "发行版本不匹配")
        prefix = "skyward-" + revision + ("-beta" if job["track"] == "beta" else "")
        suffix = "-vendor_boot" if job["partition"] == "vendor_boot" else ""
        return f"{prefix}-{job['device']}-{job['version']}{suffix}"
    require(re.fullmatch(r"[0-9a-f]{40}", revision), "需要完整的提交标识")
    return f"Skyward-{job['model']}-{job['track']}-{job['version']}-{job['partition']}-{revision[:7]}"


def builds(device=ALL_PHONES, track=catalog.ALL_TRACKS, tag=""):
    """Main and version tags share one inventory. Manual runs may select a subset."""
    stable = catalog.load(ROOT / catalog.MANIFEST)
    beta = catalog.load(ROOT / catalog.BETA_MANIFEST)
    require(set(stable) == set(catalog.SUFFIXES) and beta.keys() <= stable.keys(), "底包清单与适配机型不一致")
    profiles = {p.stem: catalog.load(p) for p in sorted((ROOT / "devices").glob("*.toml"))}
    names = {key: cfg["device"]["model"].replace("Xiaomi", "小米") for key, cfg in profiles.items()}
    require(len(set(names.values())) == len(names), "机型显示名称重复")
    if tag:
        require(tag == version_tag(), "标签与工作区版本不一致")
        require(device == ALL_PHONES and track == catalog.ALL_TRACKS, "发行标签必须构建全部适配机型与渠道")
    selected = list(stable) if device == ALL_PHONES else [k for k, n in names.items() if n == device]
    require(selected, "请选择列表内的机型")
    tracks = list(catalog.MANIFESTS) if track == catalog.ALL_TRACKS else [catalog.track_id(track)]

    jobs = []
    for key in selected:
        for channel in tracks:
            if channel == "beta" and key not in beta:
                continue
            _, pin = device_image.profile(key, channel)
            cfg = profiles[key]
            version = pin["version"] if pin else cfg["stock"]["version"]
            digest = pin["sha256"] if pin else cfg["stock"]["recovery"]
            partition = pin["partition"] if pin else "recovery"
            model = cfg["device"]["model"].replace(" ", "-")
            require(re.fullmatch(r"[A-Za-z0-9._-]+", model) and re.fullmatch(r"[A-Za-z0-9._-]+", version)
                    and re.fullmatch(r"[0-9a-f]{64}", digest), "不合法的机型、版本或原厂摘要")
            jobs.append(dict(device=key, name=names[key], model=model, track=channel,
                             label=catalog.LABELS[channel], version=version, partition=partition,
                             firmware=version if pin else "", digest=digest))
    require(jobs, "所选机型没有该渠道的底包，请更换渠道")
    return jobs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", default=ALL_PHONES)
    parser.add_argument("--track", default=catalog.ALL_TRACKS)
    parser.add_argument("--tag", default="")
    parser.add_argument("--commit", default="")
    args = parser.parse_args()
    try:
        jobs = builds(args.device, args.track, args.tag)
        if args.tag or args.commit:
            for job in jobs:
                job["stem"] = stem(job, args.tag or args.commit)
            require(len({j["stem"] for j in jobs}) == len(jobs), "输出文件名冲突")
    except ValueError as error:
        parser.error(str(error))

    if "GITHUB_STEP_SUMMARY" in os.environ:
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as out:
            print(f"### 构建计划 · {len(jobs)} 份镜像\n", file=out)
            print("| 机型 | 底包渠道 | 完整版本 | 目标分区 |\n|---|---|---|---|", file=out)
            for j in jobs:
                print(f"| {j['name']} | {j['label']} | {j['version']} | `{j['partition']}` |", file=out)
    print(json.dumps({"include": jobs}, ensure_ascii=False, separators=(",", ":")))


if __name__ == "__main__":
    main()
