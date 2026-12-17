"""Import legacy desktop settings once during setup, leaving skill secrets for their owners."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def migrate(source, path, binary, preview):
    previous = source.with_name(".env.pre-preferences")
    if previous.exists():
        raise SystemExit(f"Move {previous} aside before importing {source}")
    prefs = json.loads(path.read_text()) if path.exists() else {}
    for line in source.read_text().splitlines():
        key, sep, value = line.partition("=")
        if not sep or not key.strip().startswith("SAAMBHA_"):
            continue
        name = key.strip()[8:].lower()
        value = value.strip()
        if name == "preferences_file" and Path(value).expanduser() != path:
            raise SystemExit("Set SAAMBHA_PREFERENCES_FILE in the environment to select your existing profile before upgrading")
        if name in ("harness", "effort"):
            if prefs.get(name) is None:
                prefs[name] = value
        elif name == "auto_compact":
            if prefs.get(name) is None:
                prefs[name] = float(value)
        elif name in ("agy_model", "builtin_model", "claude_model", "codex_model"):
            prefs.setdefault("models", {}).setdefault(name.removesuffix("_model"), value)
        elif name not in ("prompt", "open_conversation", "preferences_file"):
            prefs.setdefault("advanced", {}).setdefault(name, int(value) if value.isdecimal() else value)

    if prefs or preview:
        path.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=path.parent) as folder:
            candidate = Path(folder) / "preferences.json"
            candidate.write_text(json.dumps(prefs, indent=2))
            candidate.chmod(0o600)
            subprocess.run([binary, "--preferences-file", candidate, "settings"],
                           check=True, stdout=None if preview else subprocess.DEVNULL)
            if preview:
                return
            os.replace(candidate, path)
    source.chmod(0o600)
    source.rename(previous)
    print(f"Archived {source} as {previous}. Transfer any skill secrets to their skills before deleting it.")


if __name__ == "__main__":
    migrate(Path(".env"), Path(os.environ.get("SAAMBHA_PREFERENCES_FILE",
            "~/.local/share/saambha/preferences.json")).expanduser(), "target/release/saambha",
            preview=sys.argv[1:] == ["--preview"])
