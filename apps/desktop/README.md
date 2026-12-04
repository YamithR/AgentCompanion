# AgentCompanion — app de escritorio (Tauri 2)

- `src-tauri/` — proceso de bandeja en Rust (crate `agentcompanion`): bandeja, ventanas, atajos, configuración.
- `ui/` — frontend Vite + Svelte 5 + TypeScript, una entrada HTML por ventana
  (`clipnotes`, `translator`, `converter`, `settings`, `about`, `overlay`).

## Desarrollo

```powershell
cd apps/desktop/ui
npm install
npm run tauri dev      # arranca Vite (5173) y la app en modo debug
npm run build          # svelte-check (falla con warnings) + vite build → ui/dist
```

`npm run tauri` usa `scripts/tauri.mjs`, que fija `TAURI_APP_PATH=../src-tauri` (el CLI no encuentra
`src-tauri` desde `ui/` por sí solo).

`cargo build -p agentcompanion` funciona sin `vendor/`: `build.rs` quita del config **solo para esa
compilación** el sidecar y los recursos que faltan (y lo avisa con `cargo:warning`).

## MSI (orden obligatorio)

```powershell
cargo xtask fetch                 # vendor/bin, vendor/models, vendor/licenses
cargo xtask build-worker --release
cargo xtask notices               # vendor/licenses/{THIRD-PARTY-NOTICES,MODELS-NOTICE}.txt (cargo-about)
cd apps/desktop/ui; npm run tauri build -- --bundles msi
```

`tauri build` falla si falta algún recurso o el sidecar; `beforeBuildCommand` solo compila la UI.

| Origen (relativo a `src-tauri/`) | Destino en la instalación |
|---|---|
| `binaries/ac-worker-x86_64-pc-windows-msvc.exe` (externalBin `binaries/ac-worker`) | raíz (`ac-worker.exe`) |
| `../../../vendor/bin/{pdfium,onnxruntime,msvcp140,msvcp140_1,vcruntime140,vcruntime140_1}.dll` | raíz |
| `../../../vendor/models/` | `models\` |
| `../../../vendor/licenses/` (incluye `THIRD-PARTY-NOTICES.txt`) | `licenses\` |

`upgradeCode` del MSI: `C848BA32-68D0-43B2-9C9A-DA3B495CC77D` (no cambiar nunca).
