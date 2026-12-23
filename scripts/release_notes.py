"""Render Chinese release notes, verify release ZIPs and index a completed CI matrix."""
import argparse
import hashlib
import json
from pathlib import Path
import re
from string import Template
import zipfile

from ci_matrix import builds, stem, version_tag
from firmware_catalog import ROOT, require


def inventory(jobs, revision):
    by_name = {stem(job, revision) + ".zip": job for job in jobs}
    require(by_name and len(by_name) == len(jobs), "构建文件缺失或名称重复")
    return by_name


def render(tag, commit, repository, preview=False):
    jobs = builds(tag=tag)
    require(re.fullmatch(r"[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+", repository), "仓库名不正确")
    require(re.fullmatch(r"[a-f0-9]{40}", commit), "缺少完整提交号")
    base = f"https://github.com/{repository}"
    url = f"{base}/releases/download/{tag}"
    rows = {}
    for filename, job in inventory(jobs, tag).items():
        row = rows.setdefault(job["name"], {"partition": job["partition"]})
        require(job["track"] not in row and row["partition"] == job["partition"], "机型与渠道配置冲突")
        row[job["track"]] = f"[{job['version']}]({url}/{filename})"
    lines = ["| 机型 | 正式版底包 | Beta 底包 | 目标分区 |", "| --- | --- | --- | --- |"]
    for name, row in rows.items():
        lines.append(f"| {name} | {row['stable']} | {row.get('beta', '—')} | `{row['partition']}` |")
    path = ROOT / "ci" / "release-notes" / f"{tag}.md"
    changes = (path.read_text(encoding="utf-8").strip() if path.exists()
               else f"详细变更见[本版提交记录]({base}/commits/{commit}/)。")
    require(changes, "本版说明不能为空")
    stable = sum(j["track"] == "stable" for j in jobs)
    template = Template((ROOT / ".github/RELEASE_TEMPLATE.md").read_text(encoding="utf-8"))
    body = template.substitute(tag=tag, changes=changes, phones=len(rows), stable=stable,
                               beta=len(jobs) - stable, table="\n".join(lines), short=commit[:7],
                               checksums=url + "/SHA256SUMS", source=f"{base}/tree/{commit}",
                               devices=f"{base}/blob/{commit}/docs/xiaomi-devices.md",
                               license=f"{base}/blob/{commit}/LICENSE")
    if preview:
        return "> **仅供预览，未发布**。下载链接按发行文件名生成，公开发行后才可使用。\n\n" + body
    return body


def verify_zip(path, size):
    with zipfile.ZipFile(path) as archive:
        entries = archive.infolist()
        require(len(entries) == 1 and entries[0].filename == path.stem + ".img", f"{path.name} 镜像名或数量错误")
        require(entries[0].file_size == size, f"{path.name} 镜像长度错误")
        require(archive.testzip() is None, f"{path.name} ZIP 校验失败")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def checksum_text(digests):
    return "".join(f"{digests[name]}  {name}\n" for name in sorted(digests))


def verify_assets(directory, tag):
    expected = inventory(builds(tag=tag), tag)
    files = {p.name for p in directory.iterdir()}
    require(files == set(expected) | {"SHA256SUMS"}, "发行文件与机型清单不一致，拒绝生成草稿")
    hashes = {}
    for filename, job in expected.items():
        size = 128 if job["partition"] == "vendor_boot" else 100
        hashes[filename] = verify_zip(directory / filename, size << 20)
    require((directory / "SHA256SUMS").read_text(encoding="utf-8") == checksum_text(hashes),
            "发行 ZIP 摘要与构建产物不一致")
    return expected


def summary(jobs, revision, artifacts, run_url):
    expected = inventory(jobs, revision)
    found = {}
    for artifact in artifacts:
        name = artifact["name"]
        if not name.endswith(".zip"):
            continue
        require(name in expected and name not in found, f"多余或重名的构建包：{name}")
        require(not artifact["expired"] and artifact["size_in_bytes"] > 0, f"构建包已过期或为空：{name}")
        require(re.fullmatch(r"sha256:[a-f0-9]{64}", artifact.get("digest") or ""), f"缺少 ZIP 摘要：{name}")
        found[name] = artifact
    require(found.keys() == expected.keys(), "缺少构建包：" + ", ".join(sorted(expected.keys() - found.keys())))
    lines = [f"## 镜像下载 · {len(expected)} 份", "",
             "点击完整版本下载。请核对底包渠道与分区，使用附件 `SHA256SUMS` 校验 ZIP。", "",
             "| 机型 | 渠道 | 下载 ZIP | 目标分区 | 大小 |", "| --- | --- | --- | --- | ---: |"]
    for name, j in expected.items():
        a = found[name]
        lines.append(f"| {j['name']} | {j['label']} | [{j['version']}]({run_url}/artifacts/{a['id']}) "
                     f"| `{j['partition']}` | {a['size_in_bytes'] / (1 << 20):.1f} MiB |")
    digests = {name: a["digest"].removeprefix("sha256:") for name, a in found.items()}
    return "\n".join(lines) + "\n", checksum_text(digests)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("preview", "summary", "draft"))
    parser.add_argument("--tag", default="")
    parser.add_argument("--commit", required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--images", type=Path)
    parser.add_argument("--matrix")
    parser.add_argument("--artifacts", type=Path)
    parser.add_argument("--run-url")
    args = parser.parse_args()
    if args.mode == "summary":
        if not (args.artifacts and args.matrix and args.run_url):
            parser.error("缺少工作流产物清单或运行地址")
        table, sums = summary(json.loads(args.matrix)["include"], args.tag or args.commit,
                              json.loads(args.artifacts.read_text(encoding="utf-8"))["artifacts"], args.run_url)
        Path("SHA256SUMS").write_text(sums, encoding="utf-8")
        print(table)
        return
    if args.mode == "draft":
        if not (args.tag and args.images):
            parser.error("草稿需要发布标签和完整的镜像目录")
        expected = verify_assets(args.images, args.tag)
        # A label is presentation only. Preserve the updater's stable filename prefix.
        labels = [f"{args.images / name}#{job['name']} · {job['label']} · {job['version']} · {job['partition']}.zip"
                  for name, job in expected.items()]
        Path("assets.txt").write_text("\n".join(labels) + "\n", encoding="utf-8")
    print(render(args.tag or version_tag(), args.commit, args.repository, args.mode == "preview"), end="")


if __name__ == "__main__":
    main()
