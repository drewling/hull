# Progress: Slice 13 Emergency stabilise

Status: closed by owner direction on 2026-11-07. Backend trims landed; the accepted alpha baseline is below. Same-production-host cross-project isolation, an absolute memory budget, and the remaining broad audit are cut from this slice, not claimed as proved. Former item 2 remains ordinary Slice 04 to 11 work.

The 1/5/20-seat production-host matrix ran five samples per cohort with real SQLite and local provider/MCP fixtures. Median idle/active/post-idle process-tree RSS in KiB was 167,680/174,000/152,784, 168,288/180,752/181,472, and 167,264/182,928/175,792 respectively. Artifact source `ae6b79149d11818321a28f7deee52334d33f87f8`, SHA-256 `0468cf39fbacd46c11eb127c16029e66d3c64965c0780c858de9984c4dae1af3`; raw evidence `/private/tmp/hf1/hull-desktop-footprint-fc3836ce`. These are observations, not budgets; see [footprint evidence](../../../../docs/qa/footprint-baseline.md) for the current runner and limitations.
