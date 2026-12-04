# 0005 — Public MIT repo, three desktop platforms

Date: 2026-12-04. Status: accepted.

- The repo is `github.com/jesus-gueyp/zapframe`, public, under the MIT licence.
- Targets: macOS arm64/x64 (Metal), Linux x64/arm64 (Vulkan), Windows x64 (DX12).
- CI runs a matrix over the three systems.
- Releases are built with `cargo-dist`, plus an install script.
