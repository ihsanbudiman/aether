import json, sys
from pathlib import Path

metadata_path, out_path, desc, generated = sys.argv[1:5]
with open(metadata_path, encoding="utf-8") as fh:
    data = json.load(fh)

members = set(data.get("workspace_members", []))
# Workspace crates, including protocol-client (WebSocket/gRPC sessions).
# The id check is authoritative; the name check (for local-path
# packages with no registry source) keeps protocol-client and friends
# marked [workspace] even in metadata without workspace_members.
WORKSPACE_NAMES = {"desktop", "model", "transport", "storage", "protocol-client"}

def is_workspace(pkg):
    return pkg.get("id") in members or (
        pkg.get("name") in WORKSPACE_NAMES and not pkg.get("source")
    )

rows = {}
for pkg in data.get("packages", []):
    workspace = is_workspace(pkg)
    key = (
        pkg.get("name", ""),
        pkg.get("version", ""),
        pkg.get("license") or "NOASSERTION (not reported by cargo)",
        pkg.get("license_file") or "-",
        pkg.get("source") or "local path (workspace member)",
        pkg.get("repository") or "-",
        pkg.get("checksum") or "-",
        workspace,
    )
    rows[key] = True
    # Licence files are copied for non-workspace crates only — this
    # includes every crate protocol-client pulls in (tonic, prost,
    # tokio-tungstenite, ...), which cargo metadata lists like any
    # other dependency of the desktop binary.
    if not workspace and pkg.get("manifest_path"):
        base = Path(pkg["manifest_path"]).parent
        licenses = [f for pattern in ("LICENSE*", "COPYING*", "NOTICE*", "UNLICENSE*")
                    for f in base.glob(pattern) if f.is_file()]
        if pkg["name"] == "rune" and (base.parents[1]/"LICENSE").exists():
            licenses.append(base.parents[1]/"LICENSE")
        if pkg["name"] == "rune-theme-opencode":
            licenses.extend((base/"assets/fonts").glob("*LICENSE.txt"))
        if licenses:
            dest = Path(out_path).parent / "licenses" / (pkg["name"] + "-" + pkg["version"])
            dest.mkdir(parents=True, exist_ok=True)
            for f in licenses:
                (dest / f.name).write_bytes(f.read_bytes())

lines = [
    "Aether API Client — third-party licence summary",
    "=============================================",
    "",
    f"Generated: {generated} (UTC)",
    f"Source: {desc}",
    "",
    "One entry per crate (name + version), sorted by name. The licence",
    "string is the SPDX expression reported by cargo for that crate;",
    "full licence texts are published upstream (see Repository).",
    "Entries marked [workspace] are this project's own crates:",
    "desktop, model, transport, storage and protocol-client.",
    "Crates used only through protocol-client (for example tonic,",
    "prost and tokio-tungstenite) are listed like any other crate.",
    "",
    f"Packages listed: {len(rows)}",
    "",
]
for name, version, lic, lic_file, source, repo, checksum, is_member in sorted(rows):
    marker = " [workspace]" if is_member else ""
    lines.append(f"- {name} {version}{marker}")
    lines.append(f"    SPDX: {lic}")
    if lic_file != "-":
        lines.append(f"    License file: {lic_file}")
    lines.append(f"    Source: {source}")
    lines.append(f"    Repository: {repo}")
    if checksum != "-":
        lines.append(f"    Checksum: {checksum}")
lines.append("")
with open(out_path, "w", encoding="utf-8") as fh:
    fh.write("\n".join(lines))
