#!/usr/bin/env python3
import json, pathlib

root = pathlib.Path(__file__).resolve().parent.parent
settings = root / ".vscode" / "settings.json"

manifests = sorted(
    str(p.relative_to(root))
    for p in root.rglob("Cargo.toml")
    if "target" not in p.parts
)

data = json.loads(settings.read_text()) if settings.exists() else {}
data["rust-analyzer.linkedProjects"] = manifests
settings.parent.mkdir(exist_ok=True)
settings.write_text(json.dumps(data, indent=2) + "\n")
print(f"{len(manifests)} projects")