# Changelog

All notable changes to Xenon are documented in this file.

## [0.1.0] - 2026-12-30

### Added
- Full-place Smart Hybrid syncback engine (`xenon import`, `xenon syncback`) with full-DataModel service discovery, deterministic `.rbxmx` output, compact `.rbxm` for `Terrain` and CSGs, and cross-file `Ref` sidecars.
- 2-pass intra-file and cross-file `Ref` resolution plus lossless `BinaryString`/`SharedString` preservation and generalized `MeshPart`/CSG live patching.
- Zero-manual-steps local dev loop (`xenon dev`) with `.xenon/<place>.rbxl` build, managed Studio launch, save watcher, non-destructive `Rehydrate`, and `ReloadRequired` detection.
- Headless Roblox Open Cloud publishing (`xenon publish`) and auto-scaffolded GitHub Actions CD workflow (`.github/workflows/deploy.yml`).
- Optional Asphalt asset sync hook (`asphalt.toml`), alongside Wally and roblox-ts integrations.
- Native stdio Model Context Protocol (MCP) server (`xenon mcp`) with 22 annotated tools, 4 resources, server-side policy flags (`--read-only`, `--allow-tools`, `--disable-tools`), and global headless `--json` CLI support.
- Local HTTP Studio control plane (`xenon status`, `xenon audit`, `xenon control`, `xenon exec --wait`) supporting remote prompt approval, `ForceSync`, `Rehydrate`, live plugin configuration, on-demand Studio UI toggling, and synchronous Luau execution.

### Notes
- Forked from [Argon](https://github.com/argon-rbx/argon) (Apache-2.0) and redesigned for full-place Git source control, Open Cloud CD, and autonomous AI-agent workflows.
