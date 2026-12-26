import base64
import importlib.util
import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("sync_catalog", ROOT / "models" / "sync_catalog.py")
assert SPEC and SPEC.loader
sync_catalog = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(sync_catalog)


def encoded(text: str) -> dict:
    return {
        "encoding": "base64",
        "content": base64.b64encode(text.encode()).decode(),
    }


class FakeGitHub:
    def __init__(self, repository: str = "Owner/model"):
        self.repository = repository
        self.readme = "License: MIT. Model weights are released under MIT."
        self.assets = [
            {
                "name": "voice.pth",
                "size": 1024,
                "digest": "sha256:" + "a" * 64,
                "browser_download_url": "https://github.com/Owner/model/releases/download/v1.0.0/voice.pth",
            }
        ]
        self.license_key = "mit"

    def __call__(self, path: str):
        if path == "/repos/Owner/model":
            return {
                "full_name": "Owner/model",
                "html_url": "https://github.com/Owner/model",
                "private": False,
                "disabled": False,
                "archived": False,
                "owner": {"login": "Owner"},
                "license": {"key": self.license_key, "spdx_id": self.license_key.upper()},
            }
        if path == "/repos/Owner/model/releases/latest":
            return {
                "tag_name": "v1.0.0",
                "draft": False,
                "prerelease": False,
                "html_url": "https://github.com/Owner/model/releases/tag/v1.0.0",
                "published_at": "2026-12-01T00:00:00Z",
                "target_commitish": "main",
                "author": {"login": "Owner"},
                "assets": self.assets,
            }
        if path == "/repos/Owner/model/commits/v1.0.0":
            return {"sha": "b" * 40}
        if path == "/repos/Owner/model/contents/README.md?ref=" + "b" * 40:
            return encoded(self.readme)
        if path == "/repos/Owner/model/contents/LICENSE?ref=" + "b" * 40:
            return encoded("MIT License")
        raise sync_catalog.CatalogError(f"unexpected path: {path}")


def definition() -> dict:
    return {
        "id": "sample-voice",
        "name": "Sample Voice",
        "description": "Test model",
        "repository": "Owner/model",
        "license": {
            "spdx": "MIT",
            "name": "MIT License",
            "scope": "weights",
            "repository_license_keys": ["mit"],
            "file": "LICENSE",
            "checks": [{"path": "README.md", "contains": ["Model weights are released under MIT"]}],
        },
        "authors": [
            {
                "name": "Owner",
                "github_login": "Owner",
                "roles": ["repository_publisher"],
            }
        ],
        "credits": [{"name": "Original trainer", "roles": ["model_author"]}],
        "assets": [{"name": "voice.pth", "kind": "weights"}],
        "format": "RVC v2 (.pth)",
        "compatibility": "conversion-required",
    }


class CatalogTests(unittest.TestCase):
    def test_builds_attributed_entry_with_pinned_hash(self):
        catalog = sync_catalog.build_catalog(
            {"schema_version": 1, "models": [definition()]},
            FakeGitHub(),
        )
        entry = catalog["models"][0]
        self.assertEqual(entry["authors"][0]["tag"], "@Owner")
        self.assertEqual(entry["authors"][0]["profile_url"], "https://github.com/Owner")
        self.assertEqual(entry["source"]["commit"], "b" * 40)
        self.assertEqual(entry["artifacts"][0]["sha256"], "a" * 64)
        self.assertEqual(entry["license"]["spdx"], "MIT")
        self.assertEqual(entry["verification"]["status"], "verified")

    def test_rejects_missing_license_evidence(self):
        github = FakeGitHub()
        github.readme = "No license statement here"
        with self.assertRaisesRegex(sync_catalog.CatalogError, "license evidence"):
            sync_catalog.build_entry(definition(), github)

    def test_rejects_repository_owner_without_author_tag(self):
        bad = definition()
        bad["authors"][0]["github_login"] = "SomebodyElse"
        with self.assertRaisesRegex(sync_catalog.CatalogError, "repository owner"):
            sync_catalog.build_entry(bad, FakeGitHub())

    def test_rejects_release_asset_without_sha256_digest(self):
        github = FakeGitHub()
        github.assets[0]["digest"] = None
        with self.assertRaisesRegex(sync_catalog.CatalogError, "SHA-256 digest"):
            sync_catalog.build_entry(definition(), github)

    def test_readme_block_is_generated_and_replaced(self):
        catalog = sync_catalog.build_catalog(
            {"schema_version": 1, "models": [definition()]},
            FakeGitHub(),
        )
        initial = "# Title\n\n<!-- catalog:start -->old<!-- catalog:end -->\n\nFooter\n"
        updated = sync_catalog.update_readme(initial, catalog)
        self.assertIn("[@Owner](https://github.com/Owner)", updated)
        self.assertIn("a" * 64, updated)
        self.assertTrue(updated.endswith("Footer\n"))
        self.assertNotIn("old", updated)

    def test_checked_in_registry_and_catalog_are_consistent(self):
        registry = json.loads((ROOT / "models" / "registry.json").read_text(encoding="utf-8"))
        catalog = json.loads((ROOT / "models" / "catalog.json").read_text(encoding="utf-8"))
        registry_ids = [entry["id"] for entry in registry["models"]]
        catalog_ids = [entry["id"] for entry in catalog["models"]]
        self.assertEqual(catalog_ids, registry_ids)
        self.assertEqual(catalog["schema_version"], 2)
        for entry in catalog["models"]:
            owner = entry["source"]["repository"].split("/", 1)[0]
            self.assertTrue(any(author["github_login"].casefold() == owner.casefold() for author in entry["authors"]))
            self.assertTrue(any(author["tag"].startswith("@") for author in entry["authors"]))
            self.assertTrue(entry["license"]["spdx"])
            self.assertTrue(entry["verification"]["status"] == "verified")
            self.assertTrue(any(artifact["kind"] == "weights" for artifact in entry["artifacts"]))
            self.assertTrue(all(len(artifact["sha256"]) == 64 for artifact in entry["artifacts"]))


if __name__ == "__main__":
    unittest.main()
