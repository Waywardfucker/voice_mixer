#!/usr/bin/env python3
"""Create a Voice Mixer manifest for a prepared Linux RVC model bundle."""

import argparse
import hashlib
import json
import re
from pathlib import Path

REQUIRED_FILES = ("generator.bpk", "generator.json", "hubert_v2.bpk", "rmvpe.bpk")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="folder containing the four RVC model files")
    parser.add_argument("--id", required=True, help="lowercase model id, such as sample-voice")
    parser.add_argument("--name", required=True, help="display name for the model")
    parser.add_argument("--version", required=True, help="author's model version")
    parser.add_argument("--license", required=True, help="exact model-weight license")
    parser.add_argument("--source", required=True, help="HTTPS URL to the model author or release")
    args = parser.parse_args()

    if not re.fullmatch(r"[a-z][a-z0-9-]{0,63}", args.id):
        parser.error("--id must contain lowercase letters, digits, and hyphens")
    if not args.source.startswith("https://"):
        parser.error("--source must be an HTTPS URL")
    if not args.name.strip() or len(args.name) > 80:
        parser.error("--name must contain 1 to 80 characters")

    folder = args.folder.resolve(strict=True)
    files = []
    for filename in REQUIRED_FILES:
        path = folder / filename
        if not path.is_file() or path.is_symlink():
            parser.error(f"missing regular file: {filename}")
        files.append({"path": filename, "size": path.stat().st_size, "sha256": sha256(path)})

    try:
        json.loads((folder / "generator.json").read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        parser.error(f"generator.json is not valid UTF-8 JSON: {error}")

    manifest = {
        "format_version": 1,
        "engine": "maolan-rvc-v1",
        "id": args.id,
        "name": args.name.strip(),
        "version": args.version.strip(),
        "license": args.license.strip(),
        "source": args.source,
        "files": files,
    }
    (folder / "model.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print(f"Created {folder / 'model.json'}")


if __name__ == "__main__":
    main()
