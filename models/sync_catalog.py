#!/usr/bin/env python3
"""Build the verified Voice Mixer model catalog from GitHub metadata."""

from __future__ import annotations

import argparse
import base64
import json
import os
from pathlib import Path
import re
import sys
import time
from typing import Any, Callable
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlparse
from urllib.request import Request, urlopen


API_ROOT = "https://api.github.com"
README_START = "<!-- catalog:start -->"
README_END = "<!-- catalog:end -->"
MAX_RESPONSE_BYTES = 4 * 1024 * 1024
HEX_64 = re.compile(r"^[0-9a-f]{64}$")


class CatalogError(RuntimeError):
    pass


def github_get(path: str, token: str | None = None) -> Any:
    url = path if path.startswith("https://") else f"{API_ROOT}{path}"
    parsed = urlparse(url)
    if parsed.scheme != "https" or parsed.hostname != "api.github.com":
        raise CatalogError(f"Unexpected GitHub API URL: {url}")
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": "Voice-Mixer-Catalog-Sync/1",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    last_error: Exception | None = None
    for attempt in range(3):
        try:
            request = Request(url, headers=headers)
            with urlopen(request, timeout=25) as response:
                payload = response.read(MAX_RESPONSE_BYTES + 1)
            if len(payload) > MAX_RESPONSE_BYTES:
                raise CatalogError(f"GitHub response is too large: {path}")
            return json.loads(payload)
        except HTTPError as error:
            last_error = error
            if error.code not in (429, 500, 502, 503, 504) or attempt == 2:
                raise CatalogError(f"GitHub API returned HTTP {error.code}: {path}") from error
        except (URLError, TimeoutError, json.JSONDecodeError) as error:
            last_error = error
            if attempt == 2:
                raise CatalogError(f"GitHub API request failed: {path}: {error}") from error
        time.sleep(0.5 * (2**attempt))
    raise CatalogError(f"GitHub API request failed: {path}: {last_error}")


def decode_contents(payload: Any) -> str:
    if not isinstance(payload, dict) or payload.get("encoding") != "base64":
        raise CatalogError("Unexpected GitHub contents response")
    content = payload.get("content")
    if not isinstance(content, str):
        raise CatalogError("GitHub contents response has no text")
    try:
        return base64.b64decode(content).decode("utf-8")
    except (ValueError, UnicodeDecodeError) as error:
        raise CatalogError("GitHub contents response is not UTF-8 text") from error


def require_https(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value.startswith("https://"):
        raise CatalogError(f"{label} must be an HTTPS URL")
    parsed = urlparse(value)
    if not parsed.hostname:
        raise CatalogError(f"{label} has no host")
    return value


def github_profile(login: str) -> str:
    if not isinstance(login, str) or not re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})", login):
        raise CatalogError("Invalid GitHub login")
    return f"https://github.com/{login}"


def build_entry(definition: dict[str, Any], api: Callable[[str], Any]) -> dict[str, Any]:
    model_id = definition.get("id")
    repository = definition.get("repository")
    if not isinstance(model_id, str) or not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,63}", model_id):
        raise CatalogError("Invalid model id")
    if not isinstance(repository, str) or not re.fullmatch(
        r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository
    ):
        raise CatalogError(f"{model_id}: invalid GitHub repository")

    repo = api(f"/repos/{repository}")
    if not isinstance(repo, dict) or repo.get("full_name", "").lower() != repository.lower():
        raise CatalogError(f"{model_id}: repository metadata mismatch")
    if repo.get("private"):
        raise CatalogError(f"{model_id}: repository must be public")
    if repo.get("disabled"):
        raise CatalogError(f"{model_id}: repository is disabled")
    if repo.get("archived"):
        raise CatalogError(f"{model_id}: archived repositories are not accepted")
    owner = repo.get("owner", {}).get("login")
    if not isinstance(owner, str) or not owner:
        raise CatalogError(f"{model_id}: repository owner is missing")

    authors = []
    owner_tagged = False
    for author in definition.get("authors", []):
        login = author.get("github_login")
        if not isinstance(login, str):
            raise CatalogError(f"{model_id}: each author needs github_login")
        profile = github_profile(login)
        owner_tagged |= login.casefold() == owner.casefold()
        authors.append(
            {
                "name": str(author.get("name", login)),
                "github_login": login,
                "tag": f"@{login}",
                "profile_url": profile,
                "roles": list(author.get("roles", [])),
            }
        )
    if not owner_tagged:
        raise CatalogError(f"{model_id}: repository owner @{owner} must be listed as an author")

    release = api(f"/repos/{repository}/releases/latest")
    if not isinstance(release, dict) or not release.get("tag_name"):
        raise CatalogError(f"{model_id}: latest release is missing")
    if release.get("draft") or release.get("prerelease"):
        raise CatalogError(f"{model_id}: latest release must be stable")
    tag = str(release["tag_name"])
    if not re.fullmatch(r"[A-Za-z0-9._+-]{1,80}", tag):
        raise CatalogError(f"{model_id}: unsupported release tag")
    release_url = require_https(release.get("html_url"), f"{model_id} release URL")
    expected_release_url = f"https://github.com/{repository}/releases/tag/{tag}"
    if release_url != expected_release_url:
        raise CatalogError(f"{model_id}: unexpected release URL")

    commit = api(f"/repos/{repository}/commits/{quote(tag, safe='')}")
    commit_sha = commit.get("sha") if isinstance(commit, dict) else None
    if not isinstance(commit_sha, str) or not re.fullmatch(r"[0-9a-f]{40}", commit_sha):
        raise CatalogError(f"{model_id}: release commit SHA is missing")

    release_assets = {
        asset.get("name"): asset
        for asset in release.get("assets", [])
        if isinstance(asset, dict) and isinstance(asset.get("name"), str)
    }
    artifacts = []
    for wanted in definition.get("assets", []):
        name = wanted.get("name") if isinstance(wanted, dict) else None
        if not isinstance(name, str) or name not in release_assets:
            raise CatalogError(f"{model_id}: release asset {name!r} is missing")
        asset = release_assets[name]
        size = asset.get("size")
        if not isinstance(size, int) or size <= 0 or size > 8 * 1024 * 1024 * 1024:
            raise CatalogError(f"{model_id}: {name} has an invalid size")
        digest = asset.get("digest")
        if not isinstance(digest, str) or not digest.startswith("sha256:"):
            raise CatalogError(f"{model_id}: {name} has no GitHub SHA-256 digest")
        sha256 = digest.removeprefix("sha256:").lower()
        if not HEX_64.fullmatch(sha256):
            raise CatalogError(f"{model_id}: {name} has an invalid SHA-256 digest")
        url = require_https(asset.get("browser_download_url"), f"{model_id} {name} URL")
        if url != f"https://github.com/{repository}/releases/download/{tag}/{name}":
            raise CatalogError(f"{model_id}: unexpected download URL for {name}")
        artifacts.append(
            {
                "name": name,
                "kind": str(wanted.get("kind", "artifact")),
                "required": bool(wanted.get("required", True)),
                "size": size,
                "sha256": sha256,
                "url": url,
            }
        )
    if not any(artifact["kind"] == "weights" for artifact in artifacts):
        raise CatalogError(f"{model_id}: at least one weights asset is required")

    license_definition = definition.get("license", {})
    spdx = license_definition.get("spdx")
    if not isinstance(spdx, str) or not spdx:
        raise CatalogError(f"{model_id}: license SPDX id is required")
    license_file = str(license_definition.get("file", "README.md"))
    if Path(license_file).name != license_file:
        raise CatalogError(f"{model_id}: invalid license evidence filename")
    texts: dict[str, str] = {}

    def get_text(path: str) -> str:
        if path not in texts:
            if Path(path).name != path or not path:
                raise CatalogError(f"{model_id}: invalid evidence path")
            texts[path] = decode_contents(
                api(f"/repos/{repository}/contents/{quote(path)}?ref={quote(commit_sha)}")
            )
        return texts[path]

    repo_license = repo.get("license") or {}
    allowed_repo_keys = {
        key.lower() for key in license_definition.get("repository_license_keys", [])
    }
    if allowed_repo_keys:
        repo_key = str(repo_license.get("key", "")).lower() or str(
            repo_license.get("spdx_id", "")
        ).lower()
        if repo_key not in allowed_repo_keys:
            raise CatalogError(
                f"{model_id}: GitHub license {repo_key or 'missing'} does not match {spdx}"
            )
    checks = license_definition.get("checks", [])
    if not checks:
        raise CatalogError(f"{model_id}: explicit license evidence checks are required")
    for check in checks:
        path = check.get("path")
        markers = check.get("contains", [])
        if not isinstance(path, str) or not markers:
            raise CatalogError(f"{model_id}: invalid license evidence check")
        text = get_text(path)
        missing = [marker for marker in markers if not isinstance(marker, str) or marker not in text]
        if missing:
            raise CatalogError(f"{model_id}: license evidence missing from {path}: {missing[0]!r}")
    if license_file not in texts:
        get_text(license_file)

    credits = []
    for credit in definition.get("credits", []):
        name = credit.get("name")
        if not isinstance(name, str) or not name.strip():
            raise CatalogError(f"{model_id}: invalid credit")
        entry = {
            "name": name.strip(),
            "roles": list(credit.get("roles", [])),
        }
        if "url" in credit:
            entry["url"] = require_https(credit["url"], f"{model_id} credit URL")
        credits.append(entry)

    compatibility = definition.get("compatibility")
    if compatibility not in ("native-package", "conversion-required"):
        raise CatalogError(f"{model_id}: invalid compatibility value")

    return {
        "id": model_id,
        "name": str(definition.get("name", model_id)),
        "description": str(definition.get("description", "")),
        "format": str(definition.get("format", "RVC")),
        "compatibility": {
            "voice_mixer": compatibility,
            "status": "upstream-rvc",
            "manual_install": compatibility == "conversion-required",
        },
        "license": {
            "spdx": spdx,
            "name": str(license_definition.get("name", spdx)),
            "scope": str(license_definition.get("scope", "weights")),
            "url": f"https://github.com/{repository}/blob/{commit_sha}/{license_file}",
            "verified_from": license_file,
        },
        "source": {
            "repository": repository,
            "url": require_https(repo.get("html_url"), f"{model_id} repository URL"),
            "release_url": release_url,
            "tag": tag,
            "commit": commit_sha,
            "published_at": str(release.get("published_at", "")),
            "release_publisher": str(release.get("author", {}).get("login", "")),
            "archived": False,
        },
        "authors": authors,
        "credits": credits,
        "artifacts": artifacts,
        "recommended": definition.get("recommended", {}),
        "verification": {
            "status": "verified",
            "method": "GitHub API, pinned commit, declared license text, release SHA-256 digest",
            "checks": ["public-active-repository", "owner-author-tagged", "stable-release",
                       "immutable-commit", "license-evidence", "asset-sha256-digest"],
        },
    }


def build_catalog(registry: dict[str, Any], api: Callable[[str], Any]) -> dict[str, Any]:
    if registry.get("schema_version") != 1:
        raise CatalogError("Unsupported registry schema version")
    definitions = registry.get("models")
    if not isinstance(definitions, list) or not definitions:
        raise CatalogError("Registry must contain at least one model")
    models = [build_entry(definition, api) for definition in definitions]
    ids = [model["id"] for model in models]
    if len(ids) != len(set(ids)):
        raise CatalogError("Registry contains duplicate model ids")
    return {
        "schema_version": 2,
        "policy": {
            "verification": "Only allowlisted public repositories with a stable release, immutable commit, declared weights license and GitHub SHA-256 asset digest are included.",
            "distribution": "Catalog stores metadata and links. Voice weights remain in the author's GitHub release.",
            "legal_notice": "Verification checks metadata and file integrity. It does not replace the user's duty to follow the model license or voice rights.",
        },
        "models": models,
    }


def compact_size(size: int) -> str:
    value = float(size)
    for suffix in ("Б", "КиБ", "МиБ", "ГиБ"):
        if value < 1024 or suffix == "ГиБ":
            return f"{value:.1f} {suffix}" if suffix != "Б" else f"{int(value)} {suffix}"
        value /= 1024
    return f"{size} Б"


def compatibility_label(entry: dict[str, Any]) -> str:
    if entry["compatibility"]["voice_mixer"] == "native-package":
        return "Готовый пакет Voice Mixer"
    return "Нужна конвертация в `.bpk`"


def render_readme(models: list[dict[str, Any]]) -> str:
    lines = [
        README_START,
        "",
        "Этот блок обновляется [GitHub Actions](https://github.com/Waywardfucker/voice_mixer/actions/workflows/sync-model-catalog.yml) из `models/registry.json` и GitHub API. Веса остаются в релизах их авторов.",
        "",
        "Проверка каталога подтверждает публичный статус репозитория, стабильный релиз, закреплённый commit, заявленную лицензию и SHA-256 файлов, которые сообщает GitHub. Она не является юридической проверкой прав на исходный голос.",
        "",
        "| Модель | Авторы и публикатор | Лицензия весов | Версия | Совместимость |",
        "| --- | --- | --- | --- | --- |",
    ]
    for model in models:
        author_parts = []
        for author in model["authors"]:
            author_parts.append(f"[{author['tag']}]({author['profile_url']})")
        for credit in model["credits"]:
            if "model_author" in credit["roles"]:
                author_parts.append(credit["name"])
        authors = ", ".join(author_parts) or "Не указан"
        version = model["source"]["tag"]
        license_text = model["license"]["spdx"]
        lines.append(
            f"| [{model['name']}]({model['source']['release_url']}) | {authors} | "
            f"`{license_text}` | `{version}` | {compatibility_label(model)} |"
        )
    lines.extend(["", "### Карточки моделей", ""])
    for model in models:
        lines.append(f"#### {model['name']}")
        lines.append("")
        lines.append(model["description"])
        lines.append("")
        author_bits = []
        for author in model["authors"]:
            author_bits.append(f"[{author['tag']}]({author['profile_url']}) ({', '.join(author['roles'])})")
        lines.append(f"- Автор репозитория: {', '.join(author_bits)}.")
        for credit in model["credits"]:
            credit_label = f"[{credit['name']}]({credit['url']})" if "url" in credit else credit["name"]
            lines.append(f"- Участник: {credit_label} ({', '.join(credit['roles'])}).")
        lines.append(
            f"- Лицензия: [{model['license']['name']}]({model['license']['url']}) "
            f"(`{model['license']['spdx']}`), файл-источник: `{model['license']['verified_from']}`."
        )
        lines.append(
            f"- Исходник: [{model['source']['repository']}]({model['source']['url']}), "
            f"релиз [{model['source']['tag']}]({model['source']['release_url']}), commit `{model['source']['commit']}`."
        )
        lines.append(f"- Формат и совместимость: {model['format']}. **{compatibility_label(model)}**.")
        lines.append("")
        lines.append("| Файл | Тип | Размер | SHA-256 |")
        lines.append("| --- | --- | ---: | --- |")
        for artifact in model["artifacts"]:
            lines.append(
                f"| [`{artifact['name']}`]({artifact['url']}) | `{artifact['kind']}` | "
                f"{compact_size(artifact['size'])} | `{artifact['sha256']}` |"
            )
        lines.append("")
    lines.extend(
        [
            "Для моделей с пометкой «Нужна конвертация» скачайте веса только с указанной страницы релиза и "
            "соберите пакет `maolan-rvc-v1` по инструкции выше. Автоматическая загрузка исходных `.pth` в Voice Mixer "
            "не выполняется, потому что они не являются готовым пакетом приложения.",
            "",
            README_END,
        ]
    )
    return "\n".join(lines)


def update_readme(readme: str, catalog: dict[str, Any]) -> str:
    block = render_readme(catalog["models"])
    if README_START in readme or README_END in readme:
        start = readme.find(README_START)
        end = readme.find(README_END)
        if start < 0 or end < start:
            raise CatalogError("README catalog markers are malformed")
        end += len(README_END)
        return readme[:start] + block + readme[end:]
    return readme.rstrip() + "\n\n## Верифицированные модели\n\n" + block + "\n"


def dump_json(value: Any) -> str:
    return json.dumps(value, ensure_ascii=False, indent=2) + "\n"


def write_if_changed(path: Path, content: str, check: bool) -> bool:
    current = path.read_text(encoding="utf-8") if path.exists() else None
    if current == content:
        return False
    if check:
        raise CatalogError(f"Generated file is out of date: {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(content, encoding="utf-8", newline="\n")
    temporary.replace(path)
    return True


def parse_args(argv: list[str]) -> argparse.Namespace:
    root = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--registry", type=Path, default=root / "registry.json")
    parser.add_argument("--output", type=Path, default=root / "catalog.json")
    parser.add_argument("--readme", type=Path, default=root / "README.md")
    parser.add_argument("--check", action="store_true", help="fail instead of updating stale files")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv or sys.argv[1:])
    try:
        registry = json.loads(args.registry.read_text(encoding="utf-8"))
        catalog = build_catalog(registry, lambda path: github_get(path, os.getenv("GITHUB_TOKEN")))
        changed = write_if_changed(args.output, dump_json(catalog), args.check)
        readme = args.readme.read_text(encoding="utf-8") if args.readme.exists() else ""
        changed |= write_if_changed(args.readme, update_readme(readme, catalog), args.check)
    except (OSError, json.JSONDecodeError, CatalogError) as error:
        print(f"catalog sync failed: {error}", file=sys.stderr)
        return 1
    print(f"catalog synced: {len(catalog['models'])} model(s), files changed: {int(changed)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
