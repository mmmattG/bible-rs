#!/usr/bin/env python3
"""Update and validate a SideStore / AltStore source.json manifest."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import sys
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

VALID_CATEGORIES = {
    "books",
    "developer",
    "entertainment",
    "games",
    "lifestyle",
    "other",
    "photo-video",
    "social",
    "utilities",
}
HEX_COLOR_RE = re.compile(r"^#[0-9A-Fa-f]{6}$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
ISO_DATE_RE = re.compile(
    r"^\d{4}-\d{2}-\d{2}(T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2}))?$"
)


def is_https_url(value: Any) -> bool:
    if not isinstance(value, str) or not value:
        return False
    parsed = urlparse(value)
    return parsed.scheme == "https" and bool(parsed.netloc)


def validate_source(data: Any) -> list[str]:
    errors: list[str] = []
    if not isinstance(data, dict):
        return ["root must be a JSON object"]

    for key in ("name", "identifier", "sourceURL"):
        if not isinstance(data.get(key), str) or not data[key].strip():
            errors.append(f"top-level '{key}' must be a non-empty string")

    if "sourceURL" in data and not is_https_url(data["sourceURL"]):
        errors.append("top-level 'sourceURL' must be an https:// URL")
    if "iconURL" in data and not is_https_url(data["iconURL"]):
        errors.append("top-level 'iconURL' must be an https:// URL")
    if "website" in data and not is_https_url(data["website"]):
        errors.append("top-level 'website' must be an https:// URL")
    if "tintColor" in data and (
        not isinstance(data["tintColor"], str)
        or not HEX_COLOR_RE.match(data["tintColor"])
    ):
        errors.append("top-level 'tintColor' must be a #RRGGBB hex string")

    apps = data.get("apps")
    if not isinstance(apps, list) or len(apps) == 0:
        errors.append("top-level 'apps' must be a non-empty list")
        return errors

    for idx, app in enumerate(apps):
        prefix = f"apps[{idx}]"
        if not isinstance(app, dict):
            errors.append(f"{prefix} must be an object")
            continue

        for key in ("name", "bundleIdentifier", "developerName", "localizedDescription"):
            if not isinstance(app.get(key), str) or not app[key].strip():
                errors.append(f"{prefix}.{key} must be a non-empty string")

        if not is_https_url(app.get("iconURL")):
            errors.append(f"{prefix}.iconURL must be an https:// URL")
        if "tintColor" in app and (
            not isinstance(app["tintColor"], str)
            or not HEX_COLOR_RE.match(app["tintColor"])
        ):
            errors.append(f"{prefix}.tintColor must be a #RRGGBB hex string")
        if "category" in app and app["category"] not in VALID_CATEGORIES:
            errors.append(
                f"{prefix}.category '{app['category']}' not in {sorted(VALID_CATEGORIES)}"
            )

        if "appPermissions" in app:
            perms = app["appPermissions"]
            if not isinstance(perms, dict):
                errors.append(f"{prefix}.appPermissions must be an object")
            else:
                ents = perms.get("entitlements")
                if ents is not None and (
                    not isinstance(ents, list)
                    or not all(isinstance(x, str) for x in ents)
                ):
                    errors.append(
                        f"{prefix}.appPermissions.entitlements must be a list of strings"
                    )
                priv = perms.get("privacy")
                if priv is not None and (
                    not isinstance(priv, dict)
                    or not all(
                        isinstance(k, str) and isinstance(v, str)
                        for k, v in priv.items()
                    )
                ):
                    errors.append(
                        f"{prefix}.appPermissions.privacy must be a string->string object"
                    )

        versions = app.get("versions")
        if not isinstance(versions, list):
            errors.append(f"{prefix}.versions must be a list")
            continue

        seen_pairs: set[tuple[str, str | None]] = set()
        for v_idx, ver in enumerate(versions):
            vprefix = f"{prefix}.versions[{v_idx}]"
            if not isinstance(ver, dict):
                errors.append(f"{vprefix} must be an object")
                continue

            v_str = ver.get("version")
            if not isinstance(v_str, str) or not v_str.strip():
                errors.append(f"{vprefix}.version must be a non-empty string")

            build_str = ver.get("buildVersion")
            if build_str is not None and (
                not isinstance(build_str, str) or not build_str.strip()
            ):
                errors.append(f"{vprefix}.buildVersion must be a non-empty string")

            if isinstance(v_str, str):
                pair = (v_str, build_str if isinstance(build_str, str) else None)
                if pair in seen_pairs:
                    errors.append(
                        f"{vprefix} duplicates (version={v_str!r}, buildVersion={build_str!r})"
                    )
                seen_pairs.add(pair)

            date_str = ver.get("date")
            if not isinstance(date_str, str) or not ISO_DATE_RE.match(date_str):
                errors.append(f"{vprefix}.date must be an ISO-8601 date/timestamp")

            if not is_https_url(ver.get("downloadURL")):
                errors.append(f"{vprefix}.downloadURL must be an https:// URL")

            size = ver.get("size")
            if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
                errors.append(f"{vprefix}.size must be a positive integer byte count")

            if "minOSVersion" in ver and (
                not isinstance(ver["minOSVersion"], str)
                or not ver["minOSVersion"].strip()
            ):
                errors.append(f"{vprefix}.minOSVersion must be a non-empty string")

            if "sha256" in ver and (
                not isinstance(ver["sha256"], str)
                or not SHA256_RE.match(ver["sha256"])
            ):
                errors.append(f"{vprefix}.sha256 must be 64 lowercase hex characters")

        if versions and isinstance(versions[0], dict):
            latest = versions[0]
            mirror_checks = [
                ("version", "version"),
                ("versionDate", "date"),
                ("downloadURL", "downloadURL"),
                ("size", "size"),
                ("minOSVersion", "minOSVersion"),
            ]
            for app_key, ver_key in mirror_checks:
                if ver_key in latest and app.get(app_key) != latest.get(ver_key):
                    errors.append(
                        f"{prefix}.{app_key} ({app.get(app_key)!r}) does not match "
                        f"versions[0].{ver_key} ({latest.get(ver_key)!r})"
                    )

    if "news" in data and not isinstance(data["news"], list):
        errors.append("top-level 'news' must be a list")

    return errors


def atomic_write_json(path: Path, data: dict[str, Any]) -> None:
    content = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    fd, tmp_name = tempfile.mkstemp(prefix=".source.", suffix=".json", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(content)
        os.replace(tmp_name, path)
    except Exception:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
        raise


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--source",
        type=Path,
        default=Path("source.json"),
        help="Path to source.json (default: source.json)",
    )
    p.add_argument(
        "--check",
        action="store_true",
        help="Validate source.json and exit without modifying it",
    )
    p.add_argument(
        "--metadata",
        type=Path,
        help="Path to ipa-metadata.json produced by scripts/package-ios-sidestore.sh",
    )
    p.add_argument("--bundle-id", help="App bundleIdentifier (default: from metadata or dev.bible-rs.ios)")
    p.add_argument("--version", help="CFBundleShortVersionString (default: from metadata)")
    p.add_argument("--build-version", help="CFBundleVersion (default: from metadata)")
    p.add_argument(
        "--date",
        help="Release date in ISO-8601 UTC (default: current UTC timestamp)",
    )
    p.add_argument("--download-url", help="Direct HTTPS URL to the published .ipa asset")
    p.add_argument("--size", type=int, help="Exact byte size of the .ipa (default: from metadata)")
    p.add_argument("--min-os-version", help="MinimumOSVersion (default: from metadata or 17.0)")
    p.add_argument("--sha256", help="Lowercase SHA-256 hex digest of the .ipa (default: from metadata)")
    p.add_argument("--notes", help="Release notes text for this version")
    p.add_argument("--notes-file", type=Path, help="Read release notes text from a file")
    p.add_argument(
        "--max-versions",
        type=int,
        default=20,
        help="Maximum number of version entries to keep (0 = unlimited, default: 20)",
    )
    p.add_argument("--source-url", help="Optional override for top-level sourceURL")
    p.add_argument("--icon-url", help="Optional override for source and app iconURL")
    return p


def main(argv: list[str]) -> int:
    args = build_parser().parse_args(argv)

    if not args.source.is_file():
        print(f"error: source file not found: {args.source}", file=sys.stderr)
        return 1

    with args.source.open("r", encoding="utf-8") as f:
        data = json.load(f)

    if args.check:
        errors = validate_source(data)
        if errors:
            for err in errors:
                print(f"error: {err}", file=sys.stderr)
            return 1
        print(f"OK: {args.source} is valid")
        return 0

    meta: dict[str, Any] = {}
    if args.metadata is not None:
        with args.metadata.open("r", encoding="utf-8") as f:
            meta = json.load(f)

    bundle_id = args.bundle_id or meta.get("bundleIdentifier") or "dev.bible-rs.ios"
    version = args.version or meta.get("version")
    build_version = args.build_version or meta.get("buildVersion")
    size = args.size if args.size is not None else meta.get("size")
    min_os = args.min_os_version or meta.get("minOSVersion") or "17.0"
    sha256 = (args.sha256 or meta.get("sha256") or "").strip().lower() or None
    download_url = args.download_url
    release_date = args.date or dt.datetime.now(dt.timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ"
    )

    if args.notes_file is not None:
        notes = args.notes_file.read_text(encoding="utf-8").strip()
    elif args.notes is not None:
        notes = args.notes.strip()
    else:
        notes = f"Bible {version} (build {build_version})."

    missing = [
        name
        for name, val in (
            ("version", version),
            ("download-url", download_url),
            ("size", size),
        )
        if val is None or val == ""
    ]
    if missing:
        print(
            f"error: missing required values: {', '.join(missing)}", file=sys.stderr
        )
        return 1

    if args.source_url:
        data["sourceURL"] = args.source_url
    if args.icon_url:
        data["iconURL"] = args.icon_url

    apps = data.get("apps", [])
    app = next((a for a in apps if a.get("bundleIdentifier") == bundle_id), None)
    if app is None:
        print(
            f"error: bundleIdentifier '{bundle_id}' not found in {args.source}",
            file=sys.stderr,
        )
        return 1

    if args.icon_url:
        app["iconURL"] = args.icon_url

    entry: dict[str, Any] = {
        "version": str(version),
        "date": release_date,
        "localizedDescription": notes,
        "downloadURL": download_url,
        "size": int(size),
        "minOSVersion": str(min_os),
    }
    if build_version is not None and str(build_version).strip():
        entry["buildVersion"] = str(build_version).strip()
    if sha256 is not None:
        entry["sha256"] = sha256

    existing_versions = [
        v
        for v in app.get("versions", [])
        if not (
            (
                v.get("version") == entry["version"]
                and v.get("buildVersion") == entry.get("buildVersion")
            )
            or v.get("downloadURL") == entry["downloadURL"]
        )
    ]
    updated_versions = [entry] + existing_versions
    if args.max_versions > 0:
        updated_versions = updated_versions[: args.max_versions]

    app["versions"] = updated_versions
    # Mirror the newest release into legacy top-level app fields for SideStore / older AltStore compatibility.
    app["version"] = entry["version"]
    app["versionDate"] = entry["date"]
    app["versionDescription"] = entry["localizedDescription"]
    app["downloadURL"] = entry["downloadURL"]
    app["size"] = entry["size"]
    app["minOSVersion"] = entry["minOSVersion"]

    errors = validate_source(data)
    if errors:
        for err in errors:
            print(f"error: {err}", file=sys.stderr)
        return 1

    atomic_write_json(args.source, data)
    print(
        f"Updated {args.source}: {bundle_id} {entry['version']} "
        f"(build {entry.get('buildVersion', '-')}, {entry['size']} bytes)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
