# A-01 Anonymized Baseline Environment Manifest

- Captured (UTC): `2026-12-14T03:35:40.3144643Z`
- Git: `cedb8a7` (branch `feat/wave1-roadmap`)
- OS: Microsoft Windows 11 专业版 (Version `10.0.26200`, Build `26200`, 64 位)
- System DPI: `144` (`150%`)
- Win11 Classic Menu HKCU key present: `True`

## Displays & GPUs

- Screen (primary=True): bounds `3840x2160`, work_area `3840x2088`
- GPU: OrayIddDriver Device — driver `17.50.19.949` (2025-06-11)
- GPU: GameViewer Virtual Display Adapter — driver `15.6.5.199` (2026-02-28)
- GPU: NVIDIA GeForce RTX 5070 — driver `32.0.16.1714` (2026-09-17)
- GPU: AMD Radeon(TM) Graphics — driver `32.0.13036.4` (2025-02-25)

## Binary Hashes (SHA-256)

| Artifact | Path | Size (bytes) | SHA-256 |
| :--- | :--- | ---: | :--- |
| Build arem-app.exe | `%USERPROFILE%\Desktop\code\Arem\target\dist\arem-app.exe` | 22614528 | `df62b4e58fb2403ddfc2710722c95af6aff52f2f6469374f76e200197ab95cad` |
| Build arem_hook.dll | `%USERPROFILE%\Desktop\code\Arem\target\dist\arem_hook.dll` | 452608 | `339c3e93fc24cc5769f776cc47751b9ae108f3a0290af6f044ce9bf48efb51ea` |
| Running arem-app.exe (PID 29344) | `%USERPROFILE%\Desktop\code\Arem\target\dist\arem-app.exe` | 22614528 | `df62b4e58fb2403ddfc2710722c95af6aff52f2f6469374f76e200197ab95cad` |
| Nilesoft | `C:\Program Files\Nilesoft Shell\shell.dll` | 1916928 | `6df6d0b9ee39f941ef064ab4054ab7e5bb2c279bff79c7486322f8e682b06f4d` |
| Nilesoft | `C:\Program Files\Nilesoft Shell\shell.exe` | 273408 | `548fb2007054b9cf5e90d407c366f048e041f606a023f552d0c99d20ff3fa7a6` |

## Explorer Loaded Hook Modules & HKCU Handlers

- explorer.exe (PID 12480, private=309948 KiB, handles=5211): `arem_hook.dll (%USERPROFILE%\Desktop\code\Arem\target\debug\arem_hook.dll)`
- `HKCU:\Software\Classes\*\shellex\ContextMenuHandlers`: `AABdzCtx, Arem, Open With kwpsshellext, Open With qingshellext, QingNseContextMenu`
- `HKCU:\Software\Classes\Directory\shellex\ContextMenuHandlers`: `AABdzCtx, Arem, Open With kwpsshellext, Open With qingshellext, QingNseContextMenu, qkdesktopshellext`
- `HKCU:\Software\Classes\Directory\Background\shellex\ContextMenuHandlers`: `AABdzCtx, Arem, Open With kwpsshellext, Open With qingshellext, QingNseContextMenu`
- `HKCU:\Software\Classes\Folder\shellex\ContextMenuHandlers`: `(none)`

## Local Config Summary (Anonymized)

- Path: `%USERPROFILE%\AppData\Roaming\Arem\config.toml` (22711 bytes)
- Counts: `items=10`, `native_rules=6`, `quick_actions=6`, `imports=0`
