#!/usr/bin/env python3
"""Offline curation of player-submitted Lunet reports. No automatic uploads or downloads."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import tempfile
import unicodedata


FIELDS = {"format", "source", "game", "soc", "sdk", "version", "result", "settings"}
RATINGS = ("可玩", "能启动但无法正常游玩", "启动失败")
TOGGLES = {"dxvk", "vkd3d", "turnipSysmem", "panvkNoafbc", "dxvkAsync", "shaderWarmup"}
CHOICES = {
    "translator": {"auto", "box64", "fex"},
    "preset": {"default", "performance", "compatibility", "stable"},
    "perfProfile": {"balanced", "performance", "battery"},
    "syncMode": {"auto", "esync", "fsync", "ntsync", "disabled"},
    "cpuAffinity": {"auto", "allCores", "performanceCores"},
    "displayMode": {"smart", "fit", "crop", "stretch"},
    "upscaleMode": {"off", "auto", "fsr1", "cas"},
    "frameGen": {"off", "auto", "2x", "3x"},
    "windowsVersion": {"auto", "win7", "win10", "win11"},
    "gpuSpoof": {"native", "nvidiaRtx3060", "nvidiaGtx1060", "amdRx6600"},
    "dxvkHud": {"auto", "off", "fps", "compact", "full"},
}


def valid_setting(name, value):
    if name in TOGGLES:
        return type(value) is bool
    if name == "fpsLimit":
        return type(value) is int and 15 <= value <= 240
    if name == "renderScale":
        return type(value) is int and 50 <= value <= 100
    if name == "resolution":
        if not isinstance(value, str) or not re.fullmatch(r"[1-9][0-9]{2,4}x[1-9][0-9]{2,4}", value):
            return False
        w, h = map(int, value.split("x"))
        return 320 <= w <= 7680 and 240 <= h <= 4320
    return isinstance(value, str) and value in CHOICES.get(name, ())


def validate(item):
    if not isinstance(item, dict) or set(item) != FIELDS or item["format"] != "lunet-compat-1":
        raise ValueError("unknown report schema")
    source, game = item["source"], item["game"]
    if source not in ("steam", "local", "epic", "gog") or not isinstance(game, str):
        raise ValueError("bad title source or id")
    if source == "steam":
        if not re.fullmatch(r"[1-9][0-9]{0,9}", game) or int(game) > 0xffffffff:
            raise ValueError("bad Steam AppID")
    elif not re.fullmatch(r"[0-9a-f]{64}", game):
        raise ValueError("expected hashed title id")
    if item["result"] not in RATINGS or type(item["sdk"]) is not int or not 29 <= item["sdk"] <= 100:
        raise ValueError("unknown rating or SDK")
    for key in ("soc", "version"):
        text = item[key]
        if (not isinstance(text, str) or any(unicodedata.category(c).startswith("C") for c in text)
                or not 1 <= len(text.encode("utf-16-le")) // 2 <= 80):
            raise ValueError(f"bad {key}")
    settings = item["settings"]
    if not isinstance(settings, dict) or not all(valid_setting(k, v) for k, v in settings.items()):
        raise ValueError("only portable tuning fields accepted")


def ingest(db, files):
    """Commit the batch together. Report identity is content-based and excludes personal data."""
    with db:
        db.execute("""CREATE TABLE IF NOT EXISTS reports(
            digest TEXT PRIMARY KEY, source TEXT, game TEXT, soc TEXT,
            sdk INTEGER, result TEXT, payload TEXT NOT NULL)""")
        db.execute("CREATE INDEX IF NOT EXISTS by_title ON reports(source, game, soc, sdk)")
        for path in files:
            with path.open("rb") as stream:
                data = stream.read(16385)
            if len(data) > 16384:
                raise ValueError(f"{path.name} exceeds 16 KiB")
            item = json.loads(data.decode("utf-8"))
            validate(item)
            encoded = json.dumps(item, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
            digest = hashlib.sha256(encoded.encode()).hexdigest()
            db.execute("INSERT OR IGNORE INTO reports VALUES(?,?,?,?,?,?,?)", (
                digest, item["source"], item["game"], item["soc"], item["sdk"], item["result"], encoded))


def bundle(db, source, game, soc=None):
    # Do not suppress failed observations. These are reports, not device certification.
    rows = db.execute("""SELECT digest, payload FROM reports WHERE source=? AND game=?
        AND (? IS NULL OR soc=? COLLATE NOCASE) ORDER BY rowid DESC LIMIT 32""",
                      (source, game, soc, soc))
    records = []
    for digest, encoded in rows:
        if hashlib.sha256(encoded.encode("utf-8")).hexdigest() != digest:
            raise ValueError("report differs from imported content")
        item = json.loads(encoded)
        validate(item)
        if (item["source"], item["game"]) != (source, game):
            raise ValueError("mismatched title in database")
        records.append(item)
    if not records:
        raise ValueError("no matching reports")
    return {"format": "lunet-compat-library-1", "records": records}


def build_site(db, output):
    """Build a complete, local HTTPS document root. Never replace a previous release."""
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"output already exists: {output}")
    count = 0
    with tempfile.TemporaryDirectory(dir=output.parent, prefix=".lunet-compat-") as work:
        root = Path(work) / "site"
        for source, game in db.execute("SELECT DISTINCT source, game FROM reports ORDER BY source, game"):
            # bundle validates both path components against the reviewed payload first.
            data = bundle(db, source, game)
            encoded = json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
            if len(encoded) > 128 * 1024:
                raise ValueError("library exceeds the Android download limit")
            folder = root / "v1" / source
            folder.mkdir(parents=True, exist_ok=True)
            with (folder / f"{game}.json").open("xb") as out:
                out.write(encoded)
            count += 1
        if count == 0:
            raise ValueError("no reviewed reports to publish")
        root.rename(output)
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    add = commands.add_parser("import")
    add.add_argument("files", nargs="+", type=Path)
    export = commands.add_parser("export")
    export.add_argument("source", choices=("steam", "local", "epic", "gog"))
    export.add_argument("game")
    export.add_argument("--soc")
    export.add_argument("--output", type=Path, required=True)
    site = commands.add_parser("site", help="build a local, static compatibility site for reviewed reports")
    site.add_argument("--output", type=Path, required=True, help="new directory under an existing parent")
    args = parser.parse_args()
    if args.command != "import" and not args.database.is_file():
        parser.error("select an existing compatibility database")
    db = sqlite3.connect(args.database)
    try:
        if args.command == "import":
            ingest(db, args.files)
            print(f"{db.total_changes} new player reports")
        elif args.command == "site":
            count = build_site(db, args.output)
            print(f"{count} title collections written locally. No files uploaded.")
        else:
            data = bundle(db, args.source, args.game, args.soc)
            with args.output.open("x", encoding="utf-8") as out:
                json.dump(data, out, ensure_ascii=False, separators=(",", ":"))
    finally:
        db.close()


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, sqlite3.Error) as error:
        raise SystemExit(str(error)) from error
